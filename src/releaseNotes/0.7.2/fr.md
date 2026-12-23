**Vous aimez EmailOps ?** Soutenez le projet avec une [étoile sur GitHub](https://github.com/emailops/emailops) : cela aide davantage de personnes à le trouver.

### Nouveautés

- **Vos propres onglets dans la boîte de réception.** Créez un onglet à partir d'étiquettes comme l'entreprise, le sujet ou la priorité, pour tous vos comptes ou seulement certains. Une barre de filtres par étiquette affine n'importe quel onglet, et **Enregistrer en onglet** conserve la sélection. Un onglet **Newsletters** est inclus.
- **Répondez, transférez ou supprimez n'importe quel message d'une conversation**, pas seulement le dernier, avec son propre bouton **Répondre** et son menu ⋮.
- **EmailOps reste ouvert quand vous fermez la fenêtre** (macOS et Windows) : le courrier, les notifications et les envois programmés continuent. Dans **Paramètres → Système**, vous pouvez désactiver ce comportement, ouvrir EmailOps à l'ouverture de session et l'utiliser pour les liens e-mail des sites web.
- **⌘K mène partout** : vues, onglets, comptes, dossiers, filtres dynamiques et paramètres, en plus de la recherche de courriels.
- **Des graphiques dans les filtres dynamiques, qui lisent aussi les PDF joints.** **Graphique** affiche les totaux par semaine, mois ou année, et un montant présent seulement dans le PDF joint remplit désormais sa colonne.
- **Signatures HTML** avec aperçu, dans **Paramètres → Signatures**, et boutons de retrait dans l'éditeur.

### Améliorations

- **L'application s'ouvre sur Tous les comptes** quand vous en avez plusieurs.
- Les messages précédents cités dans une conversation sont repliés derrière `···`.
- Une ligne d'un filtre dynamique ouvre son courriel à côté du tableau, et marquer ou suivre de nombreuses conversations s'affiche aussitôt.
- Les recherches de plusieurs mots affichent d'abord les meilleurs résultats, et la barre latérale s'actualise seule à la fin du travail en arrière-plan.

### Confidentialité et sécurité

- La classification, les tâches et la mémoire de l'IA ignorent désormais les dossiers Indésirables et Corbeille, et ne consomment donc plus un serveur d'IA payant pour eux.
- Une mise à jour de sécurité de la bibliothèque qui nettoie le HTML des courriels.
- La vérification de connexion ne contacte plus que vos propres serveurs de messagerie, et non plus Cloudflare.
- Les téléchargements pour macOS et Windows sont aussi accompagnés de sommes de contrôle signées.

### Corrections

- **Les tâches IA** fonctionnent avec davantage de modèles, n'incluent plus ce que l'autre partie doit faire et gardent les échéances au bon jour.
- **Discuter de ce fil** reste sur ce fil et conserve les liens vers ses courriels.
- **Tous les comptes → Archives** inclut les comptes IMAP, comme iCloud.
- Des images qui restaient vides se chargent désormais : celles intégrées aux messages Outlook et celles que les newsletters lient en `http://`.
- Le mode sombre ne laisse plus de texte sombre sur fond sombre dans certaines newsletters.
- Les filtres de colonne des filtres dynamiques correspondent aux lignes du tableau, et une espace après `before:` ou `after:` ne vide plus la recherche.
