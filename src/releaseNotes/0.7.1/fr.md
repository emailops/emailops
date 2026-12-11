**Vous aimez EmailOps ?** Soutenez le projet avec une [étoile sur GitHub](https://github.com/emailops/emailops) : cela aide davantage de personnes à le trouver.

### Nouveautés

- **Chinois simplifié.** Choisissez-le comme langue d'affichage dans **Paramètres → Apparence** ; l'IA répond aussi en chinois. La recherche et les guides d'aide fonctionnent mieux en anglais, espagnol, français et allemand.
- **Outils externes (MCP).** Le chat peut utiliser des outils que d'autres applications publient via un serveur MCP. Ajoutez un serveur dans **Paramètres → Outils externes** et activez les outils que l'assistant peut utiliser ; chaque appel attend votre approbation et montre exactement ce qui serait envoyé.
- **Votre propre serveur d'IA dans l'assistant de démarrage.** Connectez Ollama, LM Studio ou un autre serveur compatible OpenAI pendant la configuration, via **Mon propre serveur**.
- **Copier un fil en Markdown** depuis le menu ⋮ du courriel, avec ou sans noms.
- **Faire un don**, à côté de Star sur GitHub, soutient EmailOps via GitHub Sponsors ou un paiement ponctuel.

### Améliorations

- **L'assistant de démarrage commence par votre boîte mail** et n'attend plus le modèle d'IA : il se télécharge en arrière-plan pendant que votre boîte se remplit, avec **Reprendre** ou **Réessayer** s'il s'arrête.
- L'agenda du calendrier ne s'ouvre à droite que lorsque vous l'ouvrez.

### Confidentialité et sécurité

- Tant qu'EmailOps est verrouillé par le mot de passe principal, l'application refuse toute action sauf le déverrouillage.
- Les paramètres n'accèdent qu'aux préférences gérées par l'interface.
- Renforcements issus de l'audit de sécurité de la v0.7.0, et une mise à jour de sécurité de la bibliothèque qui envoie le courrier.

### Corrections

- Changer le compte De d'un brouillon n'empêche plus de l'envoyer, et un brouillon Gmail avec une adresse incomplète arrive désormais dans Gmail.
- Les serveurs compatibles OpenAI fonctionnent avec une adresse sans chemin et affichent leurs modèles ; Mistral, Scaleway et Anthropic fonctionnent avec le chat.
- L'historique du chat s'affiche dès le démarrage, et la suppression de courriels dans les grandes boîtes est plus rapide.
