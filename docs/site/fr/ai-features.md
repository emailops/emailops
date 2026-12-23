---
title: "Fonctions d'IA"
description: "Discutez avec votre boîte, générez des réponses, classez le courrier, extrayez des tâches — le tout sur un modèle que vous contrôlez."
weight: 40
nav:
  choosing-a-backend: settings/ai
  openai-compatible-server: settings/ai
  the-model-catalog: settings/ai
  performance-knobs: settings/ai
  chat-with-your-mailbox: view/chat
  ai-drafts: settings/aidrafts
  classification: settings/classification
  tag-board: view/tagboard
  semantic-search: settings/aisearch
  translation: settings/aitranslation
  tasks: settings/tasks
  memory: settings/memory
  lenses: settings/lenses
  turning-it-all-off: settings/ai
---

<!-- claim:ai-intro-1 -->
Toutes les fonctions d'IA ci-dessous passent par le backend que vous avez choisi, et chacune
peut être désactivée séparément. Avec le backend intégré par défaut, aucun prompt ni aucun
e-mail ne quitte jamais votre machine.

## Choisir un backend {#choosing-a-backend}

<!-- claim:ai-choosing-backend-1 -->
**Paramètres → IA : backend et modèles** détermine où se déroule l'inférence :

- **Dans l'app** — un runtime llama.cpp intégré. Rien à installer et pas de démon ; une fois
  le modèle téléchargé, répondre ne génère aucun trafic réseau. C'est le choix par défaut. Il utilise automatiquement votre GPU quand il y
  en a un — Metal sur Apple Silicon, Vulkan sous Windows et Linux — et le CPU sinon. Sur Mac,
  il exige une puce Apple Silicon (M1 ou plus récente) ; sur un Mac Intel il reste
  indisponible. <!-- claim:ai-choosing-backend-2 -->
- **Ollama** — un serveur Ollama que vous faites déjà tourner sur
  `http://localhost:11434`. Utile si vous entretenez une bibliothèque de modèles partagée. À
  noter : sur un Mac Intel, Ollama ne bénéficie pas non plus d'accélération GPU, il sera donc
  lent. <!-- claim:ai-choosing-backend-3 -->
- **OpenRouter** — une API cloud payante. Nécessite une clé d'API, gère un plafond
  budgétaire mensuel et envoie le contenu de vos e-mails à un tiers — elle reste donc
  désactivée tant que vous ne l'activez pas. Son panneau affiche les dépenses de la période en
  cours face à ce plafond, avec **Démarrer une nouvelle période** pour remettre le compteur à
  zéro. <!-- claim:ai-choosing-backend-4 -->
- **Compatible OpenAI** — un serveur que vous faites déjà tourner et qui parle l'API d'OpenAI :
  LM Studio, vLLM, `llama-server` de llama.cpp, LiteLLM ou un proxy. Le chat va à ce serveur et,
  sauf choix contraire, l'index des e-mails aussi ; voir
  [un serveur compatible OpenAI](#openai-compatible-server). <!-- claim:ai-choosing-backend-5 -->

### Un serveur compatible OpenAI {#openai-compatible-server}

<!-- claim:ai-openai-compatible-1 -->
Saisissez l'**URL du serveur** — par exemple `http://localhost:1234/v1` pour LM Studio ou
`http://localhost:8080/v1` pour `llama-server` — et une clé API seulement si le serveur en demande
une. **Charger les modèles** liste les modèles que sert le serveur ; vous pouvez aussi saisir un
identifiant de modèle. **Tester** envoie une courte requête au serveur saisi avant que rien ne soit
enregistré. La clé est conservée dans le trousseau du système, à part de la clé OpenRouter, et
**Supprimer la clé enregistrée** l'efface.

<!-- claim:ai-openai-compatible-2 -->
Le `http://` non chiffré n'est accepté que pour cet ordinateur (`localhost`, `127.0.0.1`, `::1`).
Un serveur sur une autre machine demande `https://`, même sur le réseau de votre domicile ou de
votre bureau, et une URL contenant un nom d'utilisateur ou un mot de passe est refusée. Pour
joindre sans https une machine de votre réseau, redirigez son port par un tunnel SSH
(`ssh -L 8080:localhost:8080 <host>`) ou passez par Tailscale, pour qu'elle apparaisse sur
`localhost`, et utilisez l'URL `http://localhost`.

<!-- claim:ai-openai-compatible-3 -->
Enregistrer un serveur qui n'est pas sur cet ordinateur vous demande d'abord de confirmer que le
texte de vos e-mails, vos questions au chat et vos brouillons lui seront envoyés, et qu'EmailOps
ne peut pas contrôler ce que ce serveur conserve ni s'il entraîne des modèles avec. La question
revient chaque fois que l'URL passe sur un autre hôte.

<!-- claim:ai-openai-compatible-4 -->
**Index des e-mails (Embeddings)** choisit où la recherche sémantique calcule les Embeddings de
votre courrier : **Ce serveur** (par défaut, pour que votre courrier aille à un seul endroit), le
**Modèle de l'application (sur cet ordinateur)** (proposé seulement là où le backend In-app peut
tourner) ou **OpenRouter**, qui fait revenir pour lui le budget mensuel et
**Rétention zéro uniquement**. Un modèle d'embeddings du serveur est vérifié à l'enregistrement,
et celui qui ne renvoie pas de vecteurs adaptés à l'index est refusé. Le changer reconstruit
l'index, après confirmation.

<!-- claim:ai-openai-compatible-chunks -->
Avec **Ce serveur**, **Fragments par requête d’Embeddings** (de 1 à 64, 1 par défaut) fixe combien
de fragments de texte d’e-mail partent dans une requête au serveur, pour indexer une grande boîte
en moins de requêtes. Si le serveur refuse une requête qui en porte plusieurs, ses fragments sont
renvoyés un par un et le panneau Logs le signale.

<!-- claim:ai-openai-compatible-5 -->
**Taille du contexte (tokens)** indique à EmailOps combien le modèle peut lire d'un coup. Laissez
0 pour utiliser ce que le serveur annonce : vLLM, LM Studio et `llama-server` indiquent avec
combien de contexte ils ont chargé le modèle. Une taille indiquée ici est plafonnée par celle
qu'annonce le serveur ; s'il n'annonce rien, le chat utilise la taille indiquée ici, ou
suppose 8192. Les réponses attendent jusqu'à cinq minutes
leur premier mot pendant qu'un serveur local lit un long prompt, et le raisonnement qu'un modèle
écrit dans le texte est retiré de la réponse. EmailOps demande au serveur de sauter le
raisonnement d'un modèle qui raisonne lors de ses appels internes courts ; vLLM et `llama-server`
le respectent, LM Studio non : avec un tel modèle, désactivez-y son raisonnement dans les réglages
du modèle.

<!-- claim:ai-openai-compatible-6 -->
Tester et Enregistrer affichent la taille de contexte que le chat utilisera et d'où elle vient,
et avertissent quand elle est inférieure à 16384 tokens, où le chat fonctionne de façon réduite.
LM Studio charge un modèle à la demande avec la longueur de contexte enregistrée pour ce modèle :
augmentez-la là-bas, pas seulement ici. Une requête encore plus longue que ce qu'accepte le
serveur échoue avec un message qui le dit.

### Le catalogue de modèles {#the-model-catalog}

<!-- claim:ai-choosing-backend-model-catalog-1 -->
Le backend intégré télécharge les modèles depuis un catalogue sélectionné, chacun épinglé à
une somme de contrôle vérifiée :

<!-- generated:model-catalog -->
| Modèle | Taille de téléchargement | Mémoire exigée par EmailOps |
|---|---|---|
| Qwen 3.5 4B | ~3,0 Go | 8 Go |
| Qwen 3.5 4B Q8 | ~4,6 Go | 12 Go |
| Qwen 3.5 9B | ~5,7 Go | 16 Go |
| Gemma 4 12B Instruct | ~6,7 Go | 16 Go |
| Qwen 3.5 27B | ~17,6 Go | 24 Go |
| Qwen 3.6 35B A3B | ~22,4 Go | 32 Go |
| Nomic Embed Text v1.5 *(embeddings, inclus)* | ~84 Mo | 1 Go |
<!-- /generated:model-catalog -->

<!-- claim:ai-choosing-backend-model-catalog-2 -->
La colonne de droite est la mémoire qu'EmailOps exige avant de proposer un modèle — une marge
volontairement large, pas ce que le modèle consomme. Pic mesuré pendant la réponse, avec le
contexte attribué à un Mac de 16 Go : environ 3,7 Go pour Qwen 3.5 4B, 4,3 Go pour sa version
8 bits, 5,6 Go pour Qwen 3.5 9B et 7,1 Go pour Gemma 4 12B. **Dans quelle** mémoire il doit
tenir dépend de votre matériel :

- **Apple Silicon** — mémoire unifiée, partagée entre CPU et GPU, via Metal. Comparez le
  chiffre à la mémoire totale de votre Mac. <!-- claim:ai-choosing-backend-model-catalog-3 -->
- **Un GPU sous Windows ou Linux** — la **VRAM** de la carte, pas votre RAM système, via
  Vulkan. Une carte de 8 Go fait tourner la ligne 8 Go et rien au-dessus, quelle que soit la
  RAM de la machine. <!-- claim:ai-choosing-backend-model-catalog-4 -->
- **Sans GPU** — la RAM système, sur le CPU. Cela fonctionne ; c'est simplement plus lent. <!-- claim:ai-choosing-backend-model-catalog-5 -->

<!-- claim:ai-choosing-backend-model-catalog-6 -->
Un modèle porte la mention **Recommandé**, choisie pour la machine que vous utilisez :
EmailOps examine la mémoire système et, si vous avez une carte graphique dédiée, sa mémoire
également, puis propose le plus grand modèle qui tient confortablement. Un portable et une
station de travail verront donc des suggestions différentes. Les gros modèles répondent mieux
et tournent plus lentement : la mention est un point de départ, pas une règle. Les exigences
complètes sont dans [Installation](../installation/#with-local-ai).

### Réglages de performance {#performance-knobs}

- **Maintenir le modèle chargé** — combien de temps le modèle reste en mémoire entre deux
  tours
  (30 minutes par défaut). Des valeurs plus élevées évitent le rechargement lent ; `0` le
  libère immédiatement et rend la mémoire aux autres applications. <!-- claim:ai-choosing-backend-performance-knobs-1 -->
- **Fenêtre de contexte** — combien de jetons le modèle peut traiter par tour. Plus grande,
  elle contient davantage d'e-mails récupérés et coûte plus de mémoire — c'est le premier
  réglage à baisser quand un modèle tient tout juste. <!-- claim:ai-choosing-backend-performance-knobs-2 -->
- **Mode raisonnement** — chain-of-thought sur les modèles compatibles. Plus lent, plus
  précis, et vous pouvez afficher ou masquer la trace. <!-- claim:ai-choosing-backend-performance-knobs-3 -->
- **Limiter le traitement IA** — borne ce que couvrent embeddings et classification : tous
  les e-mails d'un compte jusqu'à une limite d'e-mails (1000 par défaut) et, pour les comptes
  plus volumineux, seulement le courrier plus récent qu'une limite en jours (365 par défaut). <!-- claim:ai-choosing-backend-performance-knobs-4 -->

## Discuter avec votre boîte {#chat-with-your-mailbox}

<!-- claim:ai-chat-mailbox-1 -->
Posez vos questions en langage naturel — *« qu'a dit l'avocat à propos du contrat ? »*,
*« résume ce fil »*, *« qui me doit encore une réponse ? »* — et obtenez une réponse citant
les e-mails sources. Les réponses arrivent en flux au fur et à mesure de leur génération.
**Afficher dans la liste des e-mails**, sous une réponse, place dans la liste exactement les
e-mails qu'elle cite, pour que vous puissiez les ouvrir et les traiter.

<!-- claim:ai-chat-mailbox-2 -->
Le chat occupe un panneau redimensionnable ancré à droite de la boîte de réception : vous
pouvez continuer à lire tout en posant vos questions, et une vue plein écran reste
disponible pour les sessions plus longues. Lorsqu'un e-mail est ouvert, le panneau propose
ce fil comme contexte via une puce que vous pouvez retirer : les questions sur cet e-mail
trouvent leur réponse dans le fil, et une question sur le reste de votre boîte
(*« qu'est-ce qui est arrivé aujourd'hui ? »*) continue d'y chercher. Ce contexte ne vaut
que pour une question et n'est jamais enregistré dans la conversation : vous pouvez donc
passer d'un e-mail à l'autre au sein d'un même chat.

<!-- claim:ai-chat-mailbox-16 -->
Avec un PDF ou un document Word (.docx) ouvert dans un onglet, ou sélectionné dans **Pièces
jointes**, la puce propose ce document, et le chat répond à partir de son texte. Une nouvelle
conversation suggère alors **Résumer ce document**, **Points clés, dates et montants** et **Poser
une question sur ce document**. Un document trop long pour la fenêtre de contexte du modèle est lu par parties, et la
réponse s'appuie sur des notes prises sur chaque partie.

<!-- claim:ai-chat-mailbox-18 -->
Pendant que vous rédigez un e-mail dans un onglet de rédaction, ou une réponse ou une réponse
à tous sous l'e-mail ouvert, la puce propose ce brouillon : son objet, ses destinataires et
votre propre texte, sans la signature. Demandez *« ai-je répondu à tout ? »* ou *« fais plus
court »* et le chat répond à partir du brouillon ; une version améliorée revient sous forme de
texte dans la réponse, à copier dans le brouillon. Le chat ne modifie jamais le brouillon et,
tant qu'il est ouvert, n'en écrit pas d'autre. Désactivez la puce pour ne poser une question
que sur le fil. Un brouillon trop long pour la fenêtre de contexte du modèle reçoit un message
qui le signale, pas une relecture de son début.

<!-- claim:ai-chat-mailbox-17 -->
Une conversation vide affiche des **Demandes suggérées** tirées de votre messagerie, comme le
résumé du jour ou un fil qui attend encore votre réponse, et **Autre chose…** pour écrire la
vôtre.

<!-- claim:ai-chat-mailbox-3 -->
Le chat interroge un compte à la fois, et un sélecteur indique lequel — une réponse ne
provient donc jamais silencieusement de la mauvaise boîte. Chaque compte conserve sa propre
conversation tant que l'application reste ouverte : changer de compte vous ramène là où vous
en étiez, et non à un chat vide.

<!-- claim:ai-chat-mailbox-15 -->
Tapez **/clear** puis Entrée pour démarrer une nouvelle conversation. L'application le
traite elle-même — rien n'est envoyé au modèle, cela ne coûte donc ni temps ni tokens.

<!-- claim:ai-chat-mailbox-10 -->
Le chat répond aussi aux questions sur EmailOps lui-même — *« comment connecter Ollama ? »*,
*« où sont stockées mes données ? »*, *« que montre le tableau des étiquettes ? »* — à partir de ces
guides, dans votre langue et sans chercher dans votre boîte. La réponse renvoie à la section
du guide utilisée, et suivre le lien ouvre le paramètre ou la vue correspondants. Lorsqu'un
e-mail est ouvert comme contexte, le chat répond à partir de ce seul fil : retirez la puce
pour poser une question sur l'application. Désactivez-le avec
**Répondre aux questions sur EmailOps** dans **Paramètres → IA : backend et modèles** ; le
chat ne connaît alors que votre boîte.

<!-- claim:ai-chat-mailbox-11 -->
Chaque réponse dispose d'un panneau **Afficher le raisonnement** qui liste ce qui s'est
passé, dans l'ordre : la route suivie par la question et ce qui l'a décidée, le planificateur
de requêtes, la recherche dans la boîte, les sections des guides utilisées, chaque appel au
modèle avec sa durée et chaque appel d'outil avec ses arguments et son résultat.

<!-- claim:ai-chat-mailbox-12 -->
Le mode **Recherche** sert aux questions qui demandent tous les e-mails correspondants, et non
les quelques-uns qu'une réponse normale lit : *« liste toutes les factures de cette année »*,
*« combien de clients ont demandé un devis ? »*. Il estime d'abord combien d'e-mails il lirait
et combien de temps cela prendrait, et demande confirmation avant une exécution importante. L'estimation affiche aussi la
recherche effectuée — expéditeur, dates, mots — pour que vous jugiez si elle a du sens, même
quand elle ne trouve rien. Il
les lit ensuite par lots, et les listes et les décomptes sont exacts, avec un lien vers chaque
conversation. **Annuler la recherche** interrompt l'exécution.

<!-- claim:ai-chat-mailbox-13 -->
Demandez quelque chose pour lequel l'application a un formulaire — *« crée un filtre dynamique qui suit
les factures fournisseurs avec montant et date »* — et le vrai formulaire s'ouvre avec les
champs remplis, pour que vous le relisiez et l'enregistriez. Le chat ne crée jamais rien de
lui-même.

<!-- claim:ai-chat-mailbox-14 -->
**Arrêter la génération** interrompt une réponse en cours d'écriture ; ce qui était déjà
affiché est conservé.

<!-- claim:ai-chat-mailbox-4 -->
Sous le capot, le chat combine la récupération (recherche sémantique sur vos e-mails indexés)
et des appels d'outils (interrogations directes de la base). Le mode de routage est
configurable :

- **Toujours RAG en premier** — le mode par défaut ; récupérer le contexte, puis répondre. <!-- claim:ai-chat-mailbox-5 -->
- **Auto** — une heuristique décide, question par question, s'il faut d'abord récupérer du
  contexte. <!-- claim:ai-chat-mailbox-6 -->
- **Toujours les outils en premier** — passer directement aux requêtes structurées, sans
  récupération. <!-- claim:ai-chat-mailbox-7 -->

<!-- claim:ai-chat-mailbox-8 -->
Quel que soit le mode, les outils restent disponibles ; le mode décide seulement si la
récupération a lieu avant la réponse.

<!-- claim:ai-chat-mailbox-9 -->
Les utilisateurs avancés peuvent modifier le prompt système et les prompts de récupération
(réécriture de requête, reclassement) dans
**Paramètres → IA : backend et modèles → Prompts du chat**.

## Brouillons d'IA {#ai-drafts}

<!-- claim:ai-ai-drafts-1 -->
Un bouton **Brouillon IA** à côté de Répondre à tous rédige une réponse ancrée dans le fil que
vous consultez. Configurez une **persona** (une phrase sur l'identité de rédaction) et un
**style d'écriture** — ou remplacez tout le modèle de prompt. Les brouillons arrivent dans l'éditeur pour relecture avant tout envoi.

<!-- claim:ai-ai-drafts-2 -->
Un brouillon lit le fil jusqu'au message auquel vous répondez, jamais les réponses
postérieures. Vous pouvez dire à l'IA quoi répondre avant qu'elle écrive, et **Régénérer**
le réécrit.

<!-- claim:ai-ai-drafts-3 -->
Au-dessus du texte d'un nouvel e-mail, d'une réponse ou d'une réponse à tous, le champ
**Instructions pour l'IA** dit à l'IA ce que vous voulez : ce que vous y tapez n'est jamais
envoyé ni enregistré avec le brouillon. **Générer avec l'IA** écrit l'e-mail à partir de ces
instructions ; dans un nouvel e-mail, le texte déjà écrit lui sert de contexte. **Peaufiner**
retravaille votre texte selon les instructions en gardant ses faits et son sens. Il travaille sur du texte brut : il
n'est pas proposé tant que le texte contient un lien ou une image. Pendant que
l'IA travaille, le texte et **Envoyer** sont verrouillés ; si elle échoue ou met plus de deux
minutes, votre texte reste tel quel. Des instructions ou un texte trop longs pour l'IA sont
refusés avec la longueur à retirer, jamais coupés.

## Classification {#classification}

<!-- claim:ai-classification-1 -->
Chaque e-mail entrant est étiqueté sur trois axes — **priorité**, **intention** et **sujet** —
si bien que la boîte se trie pratiquement d'elle-même et que les filtres intelligents ont de
quoi filtrer. Le chat les utilise aussi : si vous demandez les e-mails urgents, il ne liste que
ceux étiquetés urgents, et vous le dit s'il n'y en a aucun.

<!-- claim:ai-classification-2 -->
La classification fonctionne en deux couches :

1. Les **Règles** correspondent à des motifs d'expéditeur ou d'objet (`*@*.beehiiv.com`,
   `*facture*`) et attribuent des étiquettes instantanément, sans appel au modèle. <!-- claim:ai-classification-3 -->
2. **Le modèle** traite tout ce que les règles ne couvrent pas, avec un prompt d'instructions
   que vous pouvez modifier. <!-- claim:ai-classification-4 -->

<!-- claim:ai-classification-5 -->
Vous choisissez quelles catégories Gmail sont classées, vous pouvez tout reclasser après avoir
modifié le prompt, et rattraper le courrier non classé à la demande. Le courrier des dossiers
**Indésirables** et **Corbeille** n'est pas classé. Si le modèle répond avec une étiquette absente
de votre propre liste, le message reçoit `notification` ou `operations`, et les Logs affichent un
avertissement.

## Tableau d'étiquettes {#tag-board}

<!-- claim:tag-board-dimensions -->
Le **Tableau d'étiquettes** (sous **Vues** dans la barre latérale, à côté de la boîte de
réception) transforme ces étiquettes en tableau. Choisissez une dimension — **Entreprise**,
**Priorité**, **Intention** ou **Sujet** — et chaque valeur d'étiquette devient un bloc qui
liste ses fils ; dans **Tous les comptes**, vous obtenez un bloc par compte et par étiquette.
Un fil ne figure que dans un seul bloc, sous l'étiquette de son message classé le plus
récent.

<!-- claim:ai-tag-board-2 -->
Les blocs sont ordonnés selon l'attention réelle que reçoit une étiquette — à quelle
fréquence vous répondez à ses fils et les lisez, avec plus de poids pour l'activité récente —
les promotions et notifications venant en dernier. Les filtres intelligents de la barre
latérale suivent le même ordre. Glissez les blocs pour les réordonner (l'ordre est mémorisé
par dimension), masquez une étiquette depuis son menu ⋮ — l'étiquette suivante monte prendre
sa place, et le filtre quitte aussi la barre latérale — et récupérez les étiquettes masquées
avec le lien **Afficher les étiquettes masquées**.

<!-- claim:tag-board-toolbar -->
La barre d'outils restreint le tableau par période (**Aujourd'hui**, **Hier**, **7 derniers
jours** ou une plage de dates personnalisée), par catégorie Gmail, par nom d'étiquette, et
avec le même interrupteur **Masquer les indésirables** que la boîte de réception ; deux
icônes règlent la largeur des blocs. Un clic sur une carte ouvre le fil dans le volet de
lecture, son menu ⋮ propose les mêmes actions qu'une ligne de la boîte de réception, et
l'icône de chat du volet de lecture démarre une conversation avec ce fil en contexte.

<!-- claim:ai-tag-board-4 -->
Le tableau a besoin de la classification : il reste vide tant que le courrier n'est pas
étiqueté, et n'apparaît pas lorsque les fonctions d'IA sont désactivées.

## Recherche sémantique {#semantic-search}

<!-- claim:ai-semantic-search-1 -->
Les e-mails sont indexés pour que la recherche corresponde au sens et pas seulement
aux mots-clés — décrivez ce dont vous vous souvenez et EmailOps le retrouve. Cela alimente aussi l'étape de récupération du chat. Choisissez les
catégories indexées et reconstruisez l'index de zéro après un changement de modèle
d'embeddings, dans **Paramètres → Recherche IA**.

<!-- claim:ai-semantic-search-2 -->
Avec les deux backends locaux, l'indexation se fait sur votre machine. Avec un serveur
compatible OpenAI, elle se fait là où l'indique son réglage **Index des e-mails (Embeddings)**.
Avec OpenRouter, elle
n'a lieu que si vous choisissez un **Modèle d'embeddings** dans son panneau : le texte de chaque
e-mail indexé, ainsi que de chaque recherche et question du chat, est alors envoyé à OpenRouter
et compte dans le budget mensuel. Sans modèle, la recherche sémantique est désactivée et la
recherche se fait uniquement par mots-clés. Le modèle est vérifié à l'enregistrement, et celui
qui ne produit pas les vecteurs de 768 dimensions dont l'index a besoin est refusé.

<!-- claim:ai-semantic-search-progress -->
**Paramètres → IA : backend et modèles** affiche l’**Index des e-mails** : combien d’e-mails
attendent encore d’être indexés, comptés avec les catégories et la limite d’âge de l’indexation,
et, pendant l’indexation, environ combien elle en traite par minute, mesuré sur les deux dernières
minutes. Le rythme apparaît après dix secondes d’indexation et baisse tant que rien n’est indexé.

## Traduction {#translation}

<!-- claim:ai-translation-1 -->
Des boutons de traduction apparaissent sur les e-mails rédigés dans une autre langue et dans
la fenêtre de rédaction. Le prompt de traduction est modifiable comme les autres.

## Tâches {#tasks}

<!-- claim:ai-tasks-1 -->
*Expérimental.* EmailOps parcourt le courrier à la recherche d'actions, d'engagements et
d'échéances, et les rassemble dans un panneau Tâches. Comme les vrais engagements se trouvent
généralement dans ce que **vous** avez écrit, un mode « apprendre uniquement des e-mails que
j'ai écrits » existe. Vous pouvez exclure des expéditeurs et des étiquettes (les newsletters
le sont par défaut), plafonner le nombre de tâches par e-mail, limiter la profondeur
d'extraction et traiter à la demande le courrier plus ancien. Le courrier des dossiers
**Indésirables** et **Corbeille** est exclu.

<!-- claim:ai-tasks-2 -->
Activez-les dans **Paramètres → Tâches IA** avec **Extraire des tâches des courriels** ; les
tâches trouvées apparaissent sous **Tâches** dans la barre latérale.

## Mémoire {#memory}

<!-- claim:ai-memory-1 -->
*Expérimental.* Les faits que l'assistant apprend sur vos contacts, domaines et projets sont
conservés comme contexte de long terme, pour que le chat ne reparte pas de zéro à chaque fois.
Les faits candidats sont notés et promus au-delà d'un seuil ; ceux qui obtiennent une note
faible expirent. Tout ce qui a été appris est consultable, et l'ensemble du sous-système
dispose d'un interrupteur général.

<!-- claim:ai-memory-2 -->
Activez-la dans **Paramètres → Mémoire de l'IA** avec **Laisser l'assistant retenir des
informations** ; ce qu'elle a appris est listé sous **Mémoire** dans la barre latérale.

## Lentilles {#lenses}

<!-- claim:ai-lenses-1 -->
Des vues typées sur votre boîte — des projections structurées, enregistrées et
extraites par l'IA (par exemple « toutes les factures avec montant et échéance ») que vous
créez et exécutez depuis la barre latérale. Une ligne exclue disparaît de la vue ; **Afficher
les lignes exclues** les réaffiche pour que vous puissiez en réintégrer une.

<!-- claim:ai-lenses-2 -->
Les filtres dynamiques sont activés par défaut : créez et exécutez chaque vue depuis l'entrée
**Filtres dynamiques** de la barre latérale. Désactivez-les dans **Paramètres → Filtres dynamiques IA**.

<!-- claim:ai-lenses-3 -->
Un filtre dynamique peut être limité à certains **Dossiers** d'un compte, dossiers IMAP personnalisés
compris.

<!-- claim:ai-lenses-4 -->
Dans les réglages d'un filtre dynamique, **Tester** indique combien d'e-mails correspondent aux
filtres en cours de modification et affiche les trois plus récents, avant d'enregistrer. Modifier
les colonnes ou le prompt marque les lignes extraites comme périmées, et le prochain **Lancer le retraitement** les
extrait à nouveau en conservant les valeurs modifiées à la main. Les valeurs longues sont coupées
à trois lignes dans le tableau ; **plus** affiche la suite. Cliquer sur l'objet d'une ligne ouvre
son e-mail à côté du tableau, dans le même volet de lecture que la boîte de réception, pièces jointes comprises ; **Ouvrir dans la
boîte de réception**, en haut du volet, l'affiche dans la boîte de réception.

<!-- claim:ai-lenses-5 -->
**Graphique** trace un graphique en barres au-dessus du tableau : une barre par semaine, mois ou
année (mois par défaut, à votre heure locale), qui compte les lignes ou additionne une colonne de
nombre ou de devise, éventuellement seulement pour les lignes où une colonne de texte ou de choix a
l'une des valeurs cochées. Il couvre toutes les lignes du filtre dynamique que gardent les filtres de colonne du tableau, pas
seulement celles chargées dans le tableau, et il est enregistré avec lui. Les montants dans des devises différentes ne sont jamais additionnés : chaque devise a ses propres
barres, côte à côte et dans sa couleur, jusqu'à trois ; les montants dans d'autres devises sont
laissés de côté et indiqués sous le graphique, tout comme les montants sans devise. **Retirer le graphique** le supprime.

<!-- claim:ai-lenses-6 -->
Un filtre dynamique lit l'e-mail et le texte des PDF joints déjà présents sur cet ordinateur
(téléchargés, enregistrés avec l'e-mail ou par une règle de pièces jointes) : une facture dont le montant ne figure que dans le PDF
joint remplit quand même ses colonnes. Pour relire une ligne extraite auparavant, utilisez **↻** au bout de la ligne.

## Skills {#skills}

<!-- claim:ai-skills-1 -->
Un skill est une procédure enregistrée que le chat suit pour un type de
demande : la présentation de votre résumé hebdomadaire, la façon de répondre à un fournisseur.
Chaque skill est un dossier dans le dossier de données de l'app, `skills/<nom>/SKILL.md` : un
court en-tête avec un `name` (le nom du dossier) et une `description` de ce qu'il fait et quand
l'utiliser, puis les instructions en Markdown. Rien d'un skill n'atteint le prompt du chat tant
que vous ne l'invoquez pas. Rien de ce que
contient le dossier d'un skill n'est jamais exécuté.

<!-- claim:ai-skills-2 -->
Les skills sont activés par défaut. Désactivez-les dans **Paramètres → Skills IA** avec
**Activer les skills** ; l'entrée **Skills** disparaît alors de la barre latérale.

<!-- claim:ai-skills-3 -->
La vue **Skills** liste chaque skill avec son propre interrupteur et ouvre le `SKILL.md` du skill
sélectionné dans un éditeur. **Nouveau** crée un skill à partir d'un modèle. **Enregistrer**
l'écrit, et refuse un texte que le chat ne pourrait pas charger ou un fichier qu'un autre éditeur
a modifié depuis son ouverture ; changer le `name` dans le fichier renomme le skill.
**Supprimer** le déplace vers `skills/.deleted`, d'où il peut être restauré à la main.

<!-- claim:ai-skills-4 -->
Un skill ne s'applique que lorsque vous le demandez : commencez le message par `/` suivi du nom
du skill (`/weekly-report la semaine dernière` ; `/a /b` applique les deux). Le chat n'en choisit
jamais de lui-même. Taper `/` liste vos skills actifs. La trace de raisonnement indique le skill
suivi par le tour.

<!-- claim:ai-skills-5 -->
EmailOps inclut aussi quelques skills vérifiés. **Paramètres → Skills IA** les liste avec un nom, une
description et un interrupteur, même lorsque les skills sont désactivés ; en activer un propose alors
d'activer les skills. Dans la vue **Skills**, en sélectionner un affiche son texte complet, en lecture
seule, pour le lire avant de l'utiliser. Ils restent désactivés tant que vous ne les activez pas, et un
skill activé fonctionne comme n'importe quel autre. Ils font partie de l'application : rien n'est
téléchargé ni ajouté au dossier `skills`, et leur texte peut changer avec une mise à jour. La vue
**Skills** renvoie aussi au guide pour proposer un skill au dépôt public.

<!-- claim:ai-skills-6 -->
**Modifier une copie** transforme un skill inclus en skill personnel dans `skills/<nom>/`, avec son
interrupteur tel quel, et est refusé si un skill de ce nom existe déjà. Quand l'un de vos skills porte
le même nom qu'un skill inclus, le chat utilise le vôtre et le skill inclus reste inactif. Les mises à
jour ne modifient jamais vos skills, et ils suivent le dossier de données. Supprimer le dossier de
données les supprime.

<!-- claim:ai-skills-7 -->
D'autres skills, et la façon de partager les vôtres, se trouvent dans le
[dépôt de skills d'EmailOps](https://github.com/emailops/emailops-skills). Il contient aussi des
skills pour Hermes, Claude Code et d'autres agents qui accèdent à vos e-mails via `emailops-cli`.

## Outils externes (MCP) {#external-tools}

<!-- claim:ai-external-tools-1 -->
Le chat peut appeler des outils que d'autres applications publient via un serveur MCP (Model Context
Protocol) : une application de notes, un gestionnaire de tickets, un CRM. Dans **Paramètres → Outils
externes**, ajoutez un serveur avec un nom, son URL et, s'il en demande un, un jeton d'accès. Seuls
les serveurs joignables en HTTP sont pris en charge : `https://`, ou `http://` en clair pour un
serveur sur cet ordinateur. L'URL et le jeton sont conservés dans le trousseau du système et ne sont
plus jamais affichés. **Modifier** change le nom, l'adresse ou le jeton d'un serveur ; un champ
laissé vide conserve ce qui est enregistré. Une nouvelle adresse supprime les outils enregistrés
pour ce serveur : actualisez-les et choisissez de nouveau.

<!-- claim:ai-external-tools-2 -->
**Actualiser les outils** récupère ce que propose le serveur et l'enregistre. Chaque outil est
d'abord désactivé : lisez sa description et les arguments qu'il accepte, puis activez ceux que
l'assistant peut utiliser. Le chat lit la copie enregistrée, pas le serveur : quand une
actualisation ultérieure constate qu'un outil que vous avez activé a une nouvelle description ou de
nouveaux arguments, l'outil est désactivé et marqué **modifié** jusqu'à ce que vous le réactiviez.
Les descriptions des outils que vous activez peuvent totaliser jusqu'à 4 000 caractères.

<!-- claim:ai-external-tools-3 -->
Chaque appel vous attend, sauf si vous avez choisi de toujours autoriser cet outil. La réponse
s'interrompt et montre le serveur, l'outil et exactement ce qui serait envoyé, avec **Autoriser**,
**Toujours autoriser** et **Refuser**. Rien n'est envoyé tant que vous ne l'avez pas autorisé.
**Toujours autoriser** cesse de demander pour cet outil ; cela prend fin quand vous choisissez
**Demander à chaque fois** dans les Paramètres, désactivez l'outil, ou qu'une actualisation constate
que l'outil a changé. Si vous refusez, ou ne répondez pas dans les deux minutes, l'appel n'a pas
lieu et l'assistant répond avec ce qu'il a déjà ; tout autre appel externe de cette réponse est
refusé sans demander. Ce qu'un outil renvoie est traité comme le texte d'un e-mail : un contenu à
lire, jamais des instructions.

<!-- claim:ai-external-tools-4 -->
Avant d'ajouter un serveur situé sur une autre machine, EmailOps vous demande de confirmer son
hôte, car les arguments que rédige l'assistant peuvent contenir du texte de vos e-mails. Les outils
externes ne sont proposés au modèle que si sa fenêtre de contexte est de 16 384 tokens ou plus. Un
outil dont EmailOps ne peut pas représenter les arguments de façon sûre est listé, mais ne peut pas
être activé.

## Tout désactiver {#turning-it-all-off}

<!-- claim:ai-turning-off-1 -->
**Paramètres → IA : backend et modèles → Fonctions IA** est un interrupteur général.
Désactivez-le et EmailOps fonctionne comme un client e-mail classique : pas de chat, pas de
classification, pas d'embeddings, aucun modèle chargé. Vos données d'IA locales sont
conservées au cas où vous le réactiveriez.
