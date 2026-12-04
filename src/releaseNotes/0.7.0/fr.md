**Vous aimez EmailOps ?** Soutenez le projet avec une [étoile sur GitHub](https://github.com/emailops/emailops) : cela aide d'autres personnes à le découvrir.

**Merci à notre premier sponsor.** Envie d'être le prochain ? [Soutenez le projet](https://github.com/sponsors/emailops).

### Nouveautés

- **Sécurité et identification SMTP par compte IMAP** : choisissez la Sécurité SMTP (Automatique (selon le port), SSL/TLS, STARTTLS ou Aucune (non chiffrée)) et indiquez si le serveur SMTP demande un identifiant et un mot de passe, à l'ajout du compte ou dans ses paramètres. Sans chiffrement, aucun identifiant n'est envoyé.

### Améliorations

- **Un chat plus rapide et plus fidèle à vos e-mails** : les réponses s'affichent avec plus de fluidité, et la recherche donne à l'IA le passage qui correspond à votre question.
- **La synchronisation Gmail ralentit quand Gmail la limite**, et un message dont le téléchargement a échoué est retenté à intervalles croissants, et non à chaque synchronisation.

### Confidentialité et sécurité

- Le réglage Vérifier les nouvelles versions indique désormais que l'hébergeur du site enregistre votre adresse IP. La requête ne contient toujours ni identifiant, ni version de l'application, ni détails sur votre système.
- Mise à jour de sécurité de la bibliothèque qui lit les feuilles de calcul.

### Corrections

- Marquer comme indésirable, archiver ou supprimer dans un grand dossier IMAP n'échoue plus pour dépassement de délai, et les déplacements sont plus rapides.
- Un serveur IMAP trop lent affiche un message clair de délai dépassé.
