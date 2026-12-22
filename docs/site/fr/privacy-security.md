---
title: 'Confidentialité et sécurité'
description: "Où votre courrier est stocké, ce qui quitte votre machine, et les protections contre le courrier lui-même."
weight: 45
nav:
  where-your-data-is-stored: settings/data
  protection-from-the-mail-itself: settings/privacy
  locking-the-app: settings/privacy
---

<!-- claim:priv-intro-1 -->
EmailOps repose sur une règle : votre courrier reste sur votre machine. Cette page décrit ce
que cela signifie concrètement — où les données sont écrites, quels appels réseau existent et
quelles protections vous pouvez activer.

## Où vos données sont stockées {#where-your-data-is-stored}

<!-- claim:priv-where-data-1 -->
Tout réside dans le répertoire de données applicatives de votre système :

| Plateforme | Emplacement |
|---|---|
| macOS | `~/Library/Application Support/com.emailops.app` |
| Windows | `%APPDATA%\com.emailops.app` |
| Linux | `~/.local/share/com.emailops.app` |

<!-- claim:priv-where-data-2 -->
À l'intérieur :

- **Une base SQLite** — messages, fils, contacts, événements d'agenda, étiquettes de
  classification, embeddings de recherche et mémoire de l'IA. <!-- claim:priv-where-data-3 -->
- **Un dossier `models/`** — les modèles d'IA que vous avez téléchargés. <!-- claim:priv-where-data-4 -->
- **Un dossier `backups/`** — des copies complètes de la base qu'EmailOps fait pendant qu'il est
  ouvert : par défaut une par jour à 03:00, en ne gardant que la plus récente. Time Machine ignore
  ce dossier. Désactivez-les, passez à une par semaine, gardez-en jusqu'à trois ou supprimez-les
  dans **Paramètres → Données et sauvegardes → Sauvegardes**. <!-- claim:priv-where-data-8 -->
- **Un dossier `local-backups/`** — de petites copies de ce qui n'existe que sur cet ordinateur :
  réglages, comptes sans leurs mots de passe, règles, mémoire, tâches, filtres dynamiques et
  discussions. Les e-mails n'y sont pas. Par défaut une par jour, en gardant les sept plus
  récentes ; restaurez-en une depuis la même section. <!-- claim:priv-where-data-9 -->

<!-- claim:priv-where-data-5 -->
Pour le conserver ailleurs — un disque externe ou un volume chiffré — utilisez **Paramètres →
Données et sauvegardes → Emplacement des données**, ou le lien au bas de la première étape de
l'accueil. EmailOps y copie tout, redémarre et laisse l'ancien dossier, que vous supprimez
vous-même. Si ce disque n'est pas branché au démarrage, EmailOps le signale et se ferme au lieu
d'ouvrir une boîte vide. Un modèle ajouté avec **Utiliser un fichier existant…** n'est pas
copié : le nouveau dossier pointe vers le même fichier. EmailOps ne chiffre pas les données : choisissez un disque
chiffré ; le dossier qu'il y crée n'est lisible que par votre utilisateur. Définir `EMAILOPS_DATA_DIR` avant le lancement (pour un second profil)
l'emporte sur ce choix.

<!-- claim:priv-where-data-6 -->
**Les identifiants ne s'y trouvent pas.** Les jetons OAuth et les mots de passe IMAP vont dans
le magasin d'identifiants du système : Trousseau macOS, Gestionnaire d'identifiants Windows,
ou un trousseau Secret Service sous Linux. Ils ne sont jamais écrits dans un fichier de
configuration et survivent à la désinstallation de l'application.

<!-- claim:priv-where-data-7 -->
Supprimer un compte Gmail révoque aussi l'accès d'EmailOps chez Google ; en cas d'échec, le
journal indique où le retirer à la main. Microsoft ne permet pas à une app de révoquer son
propre accès : supprimer un compte Outlook vous renvoie donc vers les pages Microsoft où
retirer EmailOps vous-même.

## Il n'y a pas de serveur EmailOps

<!-- claim:priv-there-no-1 -->
Il n'y a pas de compte à créer, pas d'inscription et aucun backend exploité par nous — donc
nulle part où votre courrier puisse être téléversé, et rien à compromettre. L'application
ne communique qu'avec ces destinations, toutes identifiables :

| Destination | Quand | Contient votre courrier ? |
|---|---|---|
| Votre fournisseur de messagerie (Gmail, Microsoft Graph, votre serveur IMAP/SMTP) | À chaque synchronisation et envoi | Oui — c'est votre boîte |
| Votre fournisseur d'agenda (Google, Outlook) | Synchronisation du calendrier, si activée | Données d'agenda uniquement |
| Le serveur d'un lien de calendrier auquel vous êtes abonné | Toutes les quelques minutes, tant que le flux est présent | Non |
| 1.1.1.1 (Cloudflare) | Toutes les 15 secondes quand l'application est ouverte, une requête vide pour savoir s'il y a une connexion internet | Non |
| Les serveurs de l'expéditeur | Uniquement quand vous chargez les images distantes d'un message ou confirmez **Se désabonner** | Non, mais l'expéditeur peut parfois savoir que c'était vous |
| Hugging Face | Uniquement pendant le téléchargement d'un modèle que vous avez choisi | Non |
| getemailops.com | Une fois par jour, pour lire quelle est la dernière version | Non |
| Votre serveur compatible OpenAI | Uniquement si vous basculez le fournisseur d'IA dessus | **Oui — les prompts contiennent le contenu des e-mails** |
| OpenRouter | Uniquement si vous basculez le fournisseur d'IA dessus | **Oui — les prompts contiennent le contenu des e-mails** |
| Un serveur d'outils externes (MCP) que vous avez ajouté | Uniquement quand vous actualisez ses outils, ou pour un appel que vous avez autorisé | **C'est possible — les arguments d'un appel peuvent contenir du texte de vos e-mails** |

<!-- claim:priv-there-no-2 -->
Hormis vos propres fournisseurs, votre courrier ne peut atteindre un tiers que par les trois
dernières lignes, et aucune n'est configurée à l'installation d'EmailOps. OpenRouter est désactivé
par défaut et exige une modification délibérée dans **Paramètres → IA : backend et modèles** ainsi
que votre propre clé d'API. Un outil externe ne s'exécute qu'une fois que vous avez ajouté son
serveur, activé l'outil et autorisé l'appel ; voir [Outils externes](../ai-features/#external-tools).

<!-- claim:priv-there-no-5 -->
Un serveur compatible OpenAI sur cet ordinateur y garde votre courrier. Un serveur sur une autre
machine doit utiliser https, et l'enregistrer vous demande de confirmer, pour son hôte, que votre
courrier y sera envoyé et qu'EmailOps ne peut pas contrôler ce qu'il conserve ; voir
[un serveur compatible OpenAI](../ai-features/#openai-compatible-server).

<!-- claim:priv-there-no-3 -->
Si vous activez OpenRouter, chaque requête lui demande de n'utiliser que des fournisseurs qui ne
conservent pas ce qu'ils reçoivent et ne s'en servent pas pour l'entraînement ; un modèle
qu'aucun fournisseur de ce type ne sert est refusé avec une erreur, jamais envoyé malgré tout.
**Rétention zéro uniquement**, dans le même panneau, restreint cela aux fournisseurs qui ne
conservent rien après la réponse.

<!-- claim:priv-there-no-4 -->
Il en va de même pour la recherche. OpenRouter n'indexe vos e-mails que si vous avez choisi un
modèle d'embeddings dans ce panneau : le texte de chaque e-mail indexé, ainsi que de chaque
recherche et question du chat, part alors selon les mêmes règles de fournisseur. Sans modèle,
rien n'est envoyé pour l'indexation et la recherche se fait uniquement par mots-clés.

## Ce qu'EmailOps modifie dans votre boîte

<!-- claim:priv-what-emailops-1 -->
L'essentiel de ce que fait EmailOps est en lecture seule : l'application télécharge votre
courrier et en conserve une copie locale. Quelques actions atteignent délibérément le compte, pour
que ce que vous faites ici soit ce que vous voyez partout ailleurs :

| Action | Effet sur le compte |
|---|---|
| Marquer un message comme lu ou non lu | Le même message est marqué comme lu sur le compte |
| Supprimer un message | Le message est placé dans la **Corbeille** du compte (Éléments supprimés sur Outlook), où il reste récupérable jusqu'à ce que le fournisseur la vide : 30 jours sur Gmail |
| **Supprimer définitivement**, **Vider la corbeille** ou **Vider les indésirables**, sur un compte IMAP ou Outlook | Les messages sont effacés pour de bon de la corbeille ou des indésirables du compte ; aucun autre dossier n'est touché |
| Déplacer un message vers un autre dossier, ou **Confirmer** | Le message est aussi déplacé sur le compte — Confirmer le range dans le dossier des indésirables du fournisseur |
| **Pas un spam — déplacer vers la boîte de réception**, ou **Pas indésirable** sur un message des **Indésirables** | Le message revient dans la boîte de réception du compte |
| Créer, renommer ou supprimer un dossier | Le dossier change aussi sur le compte |
| Enregistrer un brouillon | Le brouillon est enregistré dans les Brouillons du compte sur Gmail et Outlook ; sur un compte IMAP, il reste sur cet ordinateur |

<!-- claim:priv-what-emailops-2 -->
Supprimer un message l'envoie à la corbeille, où il reste récupérable ; **Supprimer définitivement**
et **Vider la corbeille** / **Vider les indésirables** effacent des messages pour de bon, et seulement
après votre confirmation. La lecture est appliquée d'abord en local pour que
l'application fonctionne hors ligne, et le compte se met à jour en arrière-plan. Tout le
reste — libellés, filtres, dossiers auxquels vous n'avez pas touché — reste exactement en
l'état.

<!-- claim:priv-what-emailops-3 -->
Sauf si vous la désactivez, chaque message envoyé depuis EmailOps se termine par une courte
ligne « Envoyé avec EmailOps » qui renvoie vers getemailops.com ; décochez **Ajouter « Envoyé
avec EmailOps » à la fin des messages que j'envoie** dans **Paramètres → Signatures** pour
envoyer sans elle. Le lien porte `utm_source=email_footer`, qui indique seulement à l'outil
d'analyse du site que la visite vient d'un pied de message ; il ne contient rien qui vous
identifie, ni vous ni le destinataire.

## Aucune télémétrie

<!-- claim:priv-no-telemetry-1 -->
L'application ne collecte aucune donnée d'usage et n'envoie aucun rapport de plantage. La
seule requête qu'elle adresse au projet est la vérification quotidienne des mises à jour :
elle télécharge depuis getemailops.com un petit fichier qui indique la dernière version. Le
fichier et son adresse sont les mêmes pour tout le monde, et la requête ne contient rien sur
vos e-mails ou votre copie de l'application : ni identifiant, ni version de l'application, ni
système d'exploitation. Le site est hébergé sur AWS Amplify, qui enregistre chaque requête,
avec l'adresse IP dont elle provient, dans des journaux d'accès qu'il conserve tant que le site
y est hébergé ; Amplify ne permet ni de les désactiver ni de raccourcir cette durée. Le projet
ne lit que le nombre de requêtes par jour, le seul chiffre dont il dispose sur le nombre de
copies en service.
**Vérifier les nouvelles versions**, dans **Paramètres → Confidentialité et sécurité**, désactive
la vérification : l'application ne contacte alors plus getemailops.com et ne vous signale plus
les nouvelles versions.
(Le dépôt contient une fonctionnalité optionnelle de
traçage OpenTelemetry pour le développement local ; elle est exclue de toutes les versions
publiées.)

## IA locale par défaut

<!-- claim:priv-local-ai-1 -->
Le backend par défaut exécute les modèles dans le processus même, via un runtime llama.cpp
intégré. Pas de démon, pas de serveur local, pas de socket réseau — le modèle lit vos e-mails
depuis le processus qui les détient déjà. Classification, brouillons, embeddings, chat,
extraction de tâches et de mémoire s'y exécutent tous.

<!-- claim:priv-local-ai-2 -->
Passer à Ollama garde également l'inférence en local, simplement dans un processus séparé sur
votre machine. Seuls OpenRouter, et un serveur compatible OpenAI sur une autre machine, envoient du
contenu hors de l'appareil. Voir
[choisir un backend](../ai-features/#choosing-a-backend).

## Protection contre le courrier lui-même {#protection-from-the-mail-itself}

<!-- claim:priv-protection-from-1 -->
L'e-mail est une surface d'attaque. Les défenses côté client :

- **Blocage du contenu distant** — images externes, pixels de suivi et autres ressources
  distantes sont bloqués jusqu'à autorisation. Une bannière par e-mail permet de les charger
  une fois, ou vous pouvez faire confiance à un expéditeur de façon permanente. C'est ce qui
  empêche un expéditeur de savoir quand et combien de fois vous avez ouvert un message.
  **Paramètres → Confidentialité et sécurité**
  liste, par compte, les expéditeurs à qui vous avez fait
  confiance, avec **Révoquer** qui rebloque leurs images. <!-- claim:priv-protection-from-2 -->
- **Notation des indésirables et du courrier de masse** — chaque message est noté localement
  pour le spam et le courrier de masse non désiré. Vos corrections
  (« indésirable » / « légitime ») l'entraînent. Le courrier signalé est estompé ou masqué,
  jamais supprimé ni déplacé sur le serveur sans confirmation explicite. <!-- claim:priv-protection-from-3 -->
- **Avertissements d'usurpation** — une vérification optionnelle qui signale les messages
  paraissant venir de quelqu'un d'autre. Désactivée par défaut, car c'est la seule
  vérification qui accuse un expéditeur de fraude et celle qui dispose du moins d'indices. <!-- claim:priv-protection-from-4 -->
- **Rendu assaini** — le HTML des messages est débarrassé des scripts, gestionnaires
  d'événements et objets embarqués avant affichage, des deux côtés de l'application. Les
  pièces jointes ne sont jamais ouvertes à votre place. <!-- claim:priv-protection-from-5 -->
- **Protection des pièces jointes** — chaque pièce jointe qu'EmailOps enregistre sur le disque
  est marquée comme reçue de l'extérieur (la quarantaine sous macOS, le Mark-of-the-Web sous
  Windows), de sorte que les contrôles du système s'appliquent à sa première ouverture. Ouvrir
  une pièce jointe capable d'exécuter du code — un programme, un script, un programme
  d'installation, un raccourci ou une page web locale — demande d'abord votre confirmation, en
  nommant le fichier. <!-- claim:priv-protection-from-6 -->

## Verrouiller l'application {#locking-the-app}

<!-- claim:priv-locking-app-1 -->
Définissez un **mot de passe principal** dans **Paramètres → Confidentialité et sécurité** et
EmailOps reste verrouillé au démarrage jusqu'à sa saisie. Il n'existe aucune récupération — si
vous l'oubliez, vous réinstallez sur un répertoire de données neuf et resynchronisez depuis
votre fournisseur.

<!-- claim:priv-locking-app-2 -->
Soyons clairs sur ce que cela fait : cela verrouille l'application, cela ne chiffre **pas** la
base de données. Quiconque a accès à votre session déverrouillée et au répertoire de données
peut lire le fichier SQLite directement. Si cela fait partie de votre modèle de menace,
utilisez le chiffrement intégral du disque — FileVault sur macOS, BitLocker sur Windows, LUKS
sur Linux — c'est l'outil approprié.

<!-- claim:priv-locking-app-3 -->
Les essais erronés sont freinés : après cinq mots de passe incorrects, l'écran de
verrouillage attend 30 secondes avant d'en accepter un autre, puis le double à chaque fois
jusqu'à 15 minutes, et redémarrer l'app ne remet pas le compteur à zéro.

## Vérifier tout cela

<!-- claim:priv-auditing-any-1 -->
EmailOps est sous Apache-2.0 et développé au grand jour. Les affirmations de cette page sont
vérifiables dans le code source sur
[github.com/emailops/emailops](https://github.com/emailops/emailops), tout comme le
comportement réseau — lancez-le derrière un proxy ou avec `tcpdump` et comparez au tableau
ci-dessus. Si quelque chose ne correspond pas,
[ouvrez un ticket](https://github.com/emailops/emailops/issues).
