# Changelog

## [Unreleased]

- **Images portail allégées et publication Docker Hub (02/01/2027)** : le
  binaire Rust est désormais strippé et copié sans duplication (`dgx-portal-rs`
  188 → 139 Mo) ; l'image frontend utilise un runtime Debian minimal avec Node
  strippé, sans npm ni en-têtes (`dgx-portal-frontend` 324 → 270 Mo). Ajout du
  workflow `publish-images.yml` (tag `v*`, runner arm64 natif, tags `vX.Y.Z`,
  `X.Y.Z`, `sha-<court>`, `latest`, SBOM/provenance, skip propre si les secrets
  Docker Hub manquent), de `compose.release.yaml` (images épinglées, sans build)
  et des docs `release`/`upgrade`. Le manifeste `images.yaml` reste la source
  unique des noms.

- **Socle Compose normalisé (02/01/2027)** : `compose.yaml` (full : portail + API
  + recherche web + décisions) et `compose.minimal.yaml` (portail + API) ; le
  projet reste épinglé `ai-platform` ; services/DNS inchangés, conteneurs et
  images passés en `dgx-*` (`images.yaml`) ; healthchecks frontend, LiteLLM,
  SearXNG et décisions, `depends_on` sains, portail publié en loopback par
  défaut. `d1-decisions` passe de l'unité systemd à Compose (unité retirée,
  migration par `install.sh`). Ajout de `Makefile`, `scripts/doctor.sh`,
  `deploy/traefik/` + `scripts/check-traefik-drift.sh` + `docs/traefik.md` ;
  scripts, backup, monitoring et `deploy.sh` (attente `up --wait`) adaptés ;
  tags des images sidecars alignés (`dgx-asr`, `dgx-voice-*`, `dgx-image-gen`,
  `dgx-d1-decisions`).

- **Scrub des données de site et remise à jour de la documentation (02/01/2027)** :
  le nom d'hôte réel et l'email non génériques de l'historique courant sont
  remplacés par des valeurs d'exemple ; les exemples de comptes et les chemins
  `/root/ai-platform` des docs/scripts sont génériques ; les renvois vers
  `CLAUDE.md` (non publié) sont retirés des documents et commentaires publics.
  Correction des contradictions
  d'exposition (portail derrière Cloudflare, API servie directement par Traefik),
  des prérequis (pas de compte owner avant le premier lancement, toolchain Rust
  pour le runner), des restes Flask et des ancres cassées.
  `COMPOSE_PROJECT_NAME=ai-platform` est épinglé pour que le nom du dossier de
  clone ne change plus réseaux et volumes.

- **Surface publique de l'API durcie (29/12/2026, suite au pentest externe)** :
  seul `/v1/*` (plus `/models` et les sondes de santé) reste exposé sur
  `api.example.org` ; l'UI admin, les routes login/SSO, les découvertes
  OAuth/OIDC/MCP, Swagger/Scalar/OpenAPI, `/routes` et `/public/*` sont
  restreints aux réseaux d'exploitation au niveau de Traefik. `PROXY_BASE_URL`
  est fixé à l'origine HTTPS publique (`DGX_API`) pour que les métadonnées
  OAuth/OIDC/MCP n'annoncent plus `http://api…` ; HSTS est activé dans LiteLLM
  (`LITELLM_ENABLE_HSTS`), et le bord ajoute `Referrer-Policy` et
  `Permissions-Policy`.

- **Alias `custom/auto-model` (28/12/2026)** : `auto-model` est désormais aussi
  enregistré sous le nom `custom/auto-model`, pour les clients compatibles
  OpenAI qui préfixent l'identifiant par leur fournisseur `custom/` (par exemple
  Decepticon avec `CUSTOM_OPENAI_MODEL=auto-model`). Les deux alias suivent le
  modèle de chat en cours, sont repris au démarrage du portail et exposés par
  `/v1/models` ; les fenêtres et limites du playground/API les reconnaissent et
  la carte de supervision admin ne les affiche pas comme des modèles demandés.

- **Supervision par utilisateur : tokens décodés en direct et modèle réellement
  servi (28/12/2026)** : la carte admin de la page d’accueil individualise
  désormais les tokens par compte, y compris pour les clients API hors portail.
  - **Tokens décodés en cours** : le callback `dgx_inflight` observe les chunks
    streamés (`async_post_call_streaming_iterator_hook`) et met à jour une
    estimation par requête (contenu, raisonnement, tool-calls ; `≈` caractères/4,
    comptage exact si le chunk final porte `usage.completion_tokens`), écrite au
    plus d’une fois par seconde dans `inflight` (`tokens`, `decode_since`). La
    carte affiche les tokens décodés et le débit par utilisateur ; le portail
    reste le repli quand le callback n’a rien observé.
  - **Tokens par utilisateur** : le classement du jour expose désormais
    `Générés`, `Entrée`, `Débit moy.` (tokens générés / temps mural des requêtes,
    incluant préfill et attente) et `Requêtes` ; la ligne active montre
    `Décodés en cours` et `Générés aujourd’hui`.
  - **Modèle affiché corrigé** : la carte montre le modèle **réellement servi**
    par le moteur (`modelhealth.model`) et, seulement s’il diffère, le modèle
    **demandé** par le client (`servi : … · demandé : …`) — un alias
    `qwen4-…` routé vers le moteur qui sert un modèle Mistral n’est plus
    présenté comme le modèle servi. `auto-model` n’est pas répété.
  - Le callback reste best-effort : toute erreur d’observation est avalée, les
    chunks sont rendus inchangés, et une base `inflight` à l’ancien schéma est
    migrée à la volée (le portail tolère aussi l’ancien schéma).

- **Supervision des utilisateurs en direct (26/12/2026)** : les admins disposent
  sur la page d’accueil d’une carte « Supervision DGX en direct » (visible et
  interrogée uniquement pour eux), rafraîchie toutes les 2 s.
  - **Qui utilise le DGX maintenant** : sessions occupées par compte, âge de la
    plus ancienne, modèle(s) en cours, utilisateurs actifs et sessions du moteur
    (`/slots`), avec avatar, nom complet et rôle admin.
  - **Tokens par utilisateur** : tokens générés/en cours (estimation live du
    portail et débit de décodage), classement du jour (générés, total, requêtes)
    et lectures de cache agrégées depuis `LiteLLM_SpendLogs` (jour local), plus
    le débit global et le TTFT.
  - **Passerelle** : compteurs temps réel `/health/backlog` de LiteLLM (en vol,
    en attente, rejetées), en plus de l’état moteur ; les sources indisponibles
    sont signalées comme telles, jamais comme « personne ».
  - **API** : `GET /api/admin/live` (admin uniquement, non mis en cache par les
    15 s de `/api/home`) ; `inflight_requests.model` est enregistré par le chat
    et le Support ; `active_users` quitte `/api/home` (conservé sur
    `/system/stats` pour compatibilité).

- **Correctifs de sécurité de l’audit run-6 (24/12/2026)** : les findings
  confirmés et les principaux écarts de robustesse sont corrigés.
  - **Scellement au repos** : `PORTAL_DB_KEY` présente mais invalide est
    désormais une erreur de démarrage (plus de repli silencieux en clair) ;
    `seal()`/`seal_value()`/`seal_key()`/`seal_auth()` propagent les échecs RNG
    ou AEAD et refusent l’écriture. La mise à jour d’un serveur MCP scelle le
    nouveau header et teste avec la valeur déchiffrée ; `create_api_key` du
    Support passe par `keys::seal_key` et invalide son cache ; le gate
    `check-at-rest.sh` couvre aussi `mcp_servers.auth_header`.
  - **Rôles et quotas** : `is_admin_username` s’arrête à la ligne
    `local_users` (comme la session) au lieu de retomber sur
    `user_sources.last_is_admin` ; un admin rétrogradé retrouve donc son quota
    normal. Les connexions locales n’écrivent plus de drapeau admin d’annuaire,
    les rétrogradations le nettoient, et les clés créées par un admin sont
    rattachées à son utilisateur LiteLLM (plafond illimité maintenu tant qu’il
    est admin). La suppression de son propre compte par le propriétaire est
    refusée (la propriété serait restée liée au nom).
  - **Configuration S3** : changer `s3_endpoint`, `s3_bucket` ou
    `s3_access_key` exige de ressaisir `s3_secret_key` ; un endpoint S3 doit
    être en HTTPS (localhost excepté) tant qu’un secret est stocké.
  - **Validation** : le panneau appelle les vraies routes
    `/admin/validate` et `/admin/validate/state` ; un jeton de run dans
    `demande.txt`/`courante.log` empêche de rapporter le verdict du run
    précédent ; l’unité utilise `CacheDirectory=dgx-validation` et
    `XDG_CACHE_HOME` (fin de l’échec 226/NAMESPACE), un `UMask=0027` et un
    sandbox élargi ; `runtime/validation` est `3770 root:10001` (sticky +
    setgid) ; les logs de validation restent root:10001 0640. Le service
    reste root pour les groupes Docker/hôte : la séparation complète est
    documentée comme travail de conception restant.
  - **Médias** : les modèles image/dictée/vidéo/voix sont tarifés en unités
    équivalentes aux tokens (champs sous `litellm_params`, seuls conservés par
    LiteLLM 1.114.2) ; le `max_budget` du compte borne enfin la consommation
    GPU média. Vidéo bornée à 2–15 s, prompt image borné, cache de recherche HF
    plafonné (128 entrées, 200 caractères, skip ≤ 10 000).
  - **Auth** : réservation atomique des tentatives de connexion avant le KDF
    (une rafale concurrente ne dépasse plus 6 essais) ; challenges passkey
    consommés atomiquement (`DELETE … RETURNING`) et compteur de signature en
    compare-and-set ; `email_verified` doit être explicitement vrai pour le
    repli sur l’adresse, l’émetteur OIDC est obligatoire ; `revoke_one` compare
    un préfixe exact (plus de jokers `LIKE`) ; le renommage de clé compare la
    forme scellée.
  - **Runner/ops** : la commande est construite avant tout arrêt du modèle
    (un refus de build ne tue plus le service et ne désarme plus l’auto-reprise) ;
    `killed_for_memory` est remis à zéro au lancement ; le pipe de sortie
    tolère l’UTF-8 invalide ; un seul tokenizer d’arguments (chat, OCR,
    décisions) ; garde mémoire/verrou GPU pour l’upscale ESRGAN et la voix
    Kyutai ; timeouts réels des sondes de recherche web ; `backup.sh` définit
    `fail` avant de l’appeler ; l’archive logs-to-S3 reste dans le `mktemp`
    privé en 0600 ; les sidecars voix ont des caches HF dédiés ; SMTP du
    moniteur déchiffré ; `inflight.db` lisible par le portail (groupe 10001,
    0640) ; secrets retirés des argv `curl` de `register-media-models.sh` ;
    sortie du gate de secrets expurgée (hash + longueur) et logs de validation
    non lisibles par les autres comptes.
- **Documentation alignée** : sécurité (mode clair legacy vs clé invalide,
  S3, validation, médias), configuration (budget média), dépannage (caches voix
  dédiés), développement (tests directs sans image jetable), `SECURITY.md`
  (publication loopback du portail), `.env.example` (réglages `MEDIA_*`).

- **Documentation alignée sur l’état réel du service (23/12/2026)** : README
  (modèles API média vs outils, OCR hors API, LDAP/OIDC optionnels, 35 contrôles
  de validation), operations (NemoChonk 4 × 512k, 393 216/131 072, `LLAMA_BIN`
  dans `/etc/vllm-runner/paths.env`, hooks LiteLLM 1.114.2, restauration par
  `restore-drill.sh`, refus des pièces jointes Décisions), configuration
  (budget par défaut sans surcharge compose, `IMAGE_STEPS` par modèle,
  `WEBUI_SECRET_KEY` legacy), features (outils `generate_image`/`generate_video`,
  Décisions servies en `d1-3b`, démarrage systemd), SECURITY et security review
  (`vllm-restrict` actif + `DGX-PERIMETER`, HSTS réel, plus de test de garde de
  routes depuis Flask, cryptographie des sauvegardes), troubleshooting
  (contexte NemoChonk, cache KV par modèle, ASR à la demande), migration Rust
  (Traefik → `portal-rs`, outils de comparaison retirés), guide agent et CI.
  Aucun changement de comportement.
- **Captures d’écran de la galerie reprises en thème sombre (23/12/2026)** :
  `scripts/screenshots.py` a régénéré les captures publiques (Accueil,
  Playground, Support, Mémoire, Recherche de modèle, Demande de modèle, Admin)
  en anglais, thème sombre, avec le compte `demo` uniquement, sur le modèle et
  l’interface courants ; la vérification OCR ne relève ni e-mail, ni clé, ni
  nom de compte. Les quatre pages médias (OCR, image, vidéo, voice) ne sont
  plus publiées dans cet état : leurs anciennes captures montraient un bandeau
  de maintenance ou un état vide, et elles ne sont reprises qu’avec un sidecar
  chargé (`--media`) ; la vérification refuse désormais explicitement ces
  états. Documentation de la galerie mise à jour.
- **Hygiène du dépôt et TLS post-quantique (23/12/2026)** : historique Git
  réécrit (identité noreply, chemins et noms de voix personnels neutralisés ;
  les anciens clones doivent être refaits), sauvegarde `docker-compose`
  retirée, et veille hebdomadaire retirée du portail (assurée hors portail par
  l’opérateur). Côté TLS, l’échange de clés hybride post-quantique
  (`X25519MLKEM768`) est vérifié de bout en bout le 23/12 (visiteur →
  Cloudflare → Traefik et accès direct, avec repli classique pour les vieux
  clients) : aucun changement Traefik n’est nécessaire. Les certificats
  post-quantiques publics ne sont pas encore disponibles (Let's Encrypt MTC en
  staging, GA visée début février 2027 ; Origin CA ML-DSA annoncé pour janvier
  2027 ; réémission des chaînes edge P-256 en P-384 avant le 15 janvier 2027) :
  ne pas forcer TLS 1.3/PQ-only, prévoir un pilote d’origine ML-DSA en janvier
  2027 et re-vérifier la chaîne edge après cette date.
- **Dépendances — sortie de `rsa` 0.9.10, alerte Dependabot #19 close
  (23/12/2026)** : l’alerte RUSTSEC-2023-0071 exigeait **deux** montées pour
  vider le `Cargo.lock` — `sqlx` 0.8.6 → **0.9.1** et `jsonwebtoken` 10.4.0 →
  **12.0.0** (feature `rust_crypto`) ; seule, aucune des deux ne retire
  `rsa` 0.9.10. `jsonwebtoken` 12 vérifie RS/ES/PS avec `rsa` 0.10 (désormais
  unique, partagé avec WebAuthn) sans changer l’API ni la sémantique de
  `sso.rs` (allowlist RS256/384/512, ES256/384, PS256 ; JWKS, rotation de clé,
  nonce, audience, issuer, leeway) ; un test vérifie RS256/384/512 et PS256, et
  refuse PS384 et HS256 avant toute lecture du JWKS. Côté `sqlx`, les requêtes
  dynamiques passent par `QueryBuilder` pour les listes de paramètres (compteurs
  de connexion, réglages SSO/LDAP, SMTP du moniteur) et par `AssertSqlSafe`
  après audit pour les seuls identifiants internes fixes (tables/colonnes
  littérales, schéma du classement, DDL) ; aucune entrée utilisateur n’est
  interpolée, aucune migration SQL ni changement de schéma. Au passage
  `libsqlite3-sys` 0.30.1 → **0.40.0** ferme RUSTSEC-2026-0459. `check-deps.py`
  et `docs/operations.md` ne gardent que les ignores WebAuthn (`crypto-bigint`
  0387, `curve25519-dalek` 0620) et les avertissements `chrono`.
- **Budget illimité des administrateurs (23/12/2026)** : un compte admin
  (propriétaire ou groupe d’administration) affichait « Illimitée (admin) »
  sur l’Accueil et dans les Réglages, mais gardait l’enveloppe LiteLLM par
  défaut (200 M tokens / 7 j, issue du groupe `default_right`) et le contrôle
  de quota ne l’exemptait pas : un admin dépassant 200 M tokens sur 7 jours
  recevait « Quota dépassé » avec la date de reset. Correctif : le contrôle
  de quota ignore les admins ; leur enveloppe LiteLLM est remise à
  `max_budget: null` (illimité) au login et à la synchronisation des groupes,
  sans appliquer le quota par défaut ou de groupe ; un grant expiré ne
  restaure plus de plafond sur un admin ; la page Admin refuse de fixer un
  plafond à un compte admin (retirer le rôle admin d’abord). Promouvoir un
  compte admin efface aussi un plafond manuel et un grant actif ; le
  rétrograder (ou retirer le droit admin du groupe) resynchronise tous les
  membres, y compris ceux qui portent un plafond personnel, vers leur quota
  propre/groupe/défaut. L’enveloppe n’est réputée libérée que si LiteLLM a
  confirmé l’absence d’utilisateur ou répondu OK (une panne de la lecture ne
  passe plus pour un succès).
- **Suite de l’audit final — OCR, messages rechargés, classement (23/12/2026)** :
  - **OCR — fin de l’erreur d’hydratation React sur `/ocr`** : l’aperçu des
    entrées de l’historique est extrait par un parseur HTML pur et sans DOM
    (`lib/ocr-preview.ts`) au lieu de dépendre de `DOMParser` ; serveur et
    navigateur rendent le même libellé (`Facture 2026-117 : total 482,50 EUR`
    au lieu de `(vide)`), ce qui supprime l’erreur React #418 systématique.
    Les blocs Chandra (coordonnées, superposition, copie Markdown) et le
    format texte ligne par ligne restent inchangés ; 10 tests unitaires
    couvrent entités, accents, multi-lignes, texte brut, troncature et
    balises malformées. Le parseur borne les balises et la capture pour rester
    linéaire sur une sortie tronquée ou malformée, et la détection des blocs
    Chandra est partagée avec le rendu du résultat, linéaire et consciente des
    guillemets (un `>` dans un attribut ne masque plus `data-bbox`, une suite
    de `<div` tronqués ne fait plus geler le flux). Le balayage de pages attend
    désormais la stabilisation de l’hydratation avant de contrôler les erreurs
    React.
  - **Conversations rechargées** : un raisonnement terminé dont la durée est
    inconnue (conversations antérieures) affiche « Thought » / « Réflexion
    terminée » au lieu de « Thinking » ; « Thinking… N s » reste réservé au
    streaming et « Thought for N s » s’affiche dès que la durée est mesurée.
    Copier, Éditer et Régénérer ne dépendent plus de l’horodatage : les
    messages rechargés retrouvent leurs boutons (horodatage seulement si `ts`
    présent), et les nouveaux messages conservent `ts` et `reasoningMs` dans
    le JSON des conversations, sans migration ni changement de schéma
    (anciens messages inchangés) ; les fichiers édités (`fileEdits`) sont
    aussi conservés lors d’un enregistrement, dans la limite d’un budget de
    300 000 caractères (les édits les plus récents priment) pour ne pas
    évincer les anciens tours. Avec texte visible, le bouton Copier garde
    le libellé visible comme nom accessible (WCAG 2.5.3) ; l’annonce
    « Copié » passe par l’unique région `aria-live`. 5 tests front et
    2 tests Rust ajoutés.
  - **Lisibilité du classement sous 1024 px** : sous 360 px, le contrôle de
    période devient un `Selector` (déclencheur 32 px, cinq options complètes) ;
    à 360 px et plus, les cinq libellés tiennent grâce à un padding d’item
    réduit sous 480 px ; tous les segmentés du classement passent à 32 px de
    haut sous 1024 px (desktop : 24 px). Colonnes collantes : en-tête
    « Rank »/« Rang » entier (colonne 68 px), cellule Compte portée à 140 px
    (avatar du compte courant masqué sous 768 px pour que nom et badge
    restent entiers), métrique en colonne fixe 112 px avec `white-space:
    nowrap` (9 chiffres sur une ligne ; à partir de 10 chiffres, format
    compact localisé). Le bloc collant de 208 px laisse 112 px visibles à
    320 px, dont la colonne « Part du total » entière ; desktop et 768 px
    restent inchangés (6 colonnes, et 7 en admin, tiennent à 768 px).
- **Suivi de l’audit responsive — classement, cibles tactiles, historique
  (23/12/2026)** : deuxième passe sur les constats non bloquants du 22/12,
  sans nouvelle dépendance :
  - **Classement** : sous 1024 px, les colonnes Rang et Compte restent
    collantes pendant le défilement horizontal via le plugin Astryx
    `useTableStickyColumns` (en-tête et lignes, offsets calculés sur les
    largeurs réelles, survol/séparateurs/ombre conservés, fond accordé à
    `--color-background-surface` en thème sombre) ; largeurs resserrées sous
    1024 px (56 px + 120 px mini) pour laisser 132 px visibles à 320 px ; un
    indice de défilement FR/EN n’apparaît que si le tableau déborde vraiment.
  - **Cibles tactiles** : boutons icône portés à 36 px (en-tête Playground,
    fermeture d’onglet, actions de l’historique, trombone, Snippets/Compétences,
    pied du tiroir, fermeture des Réglages, suppression de notification,
    actions d’un message en attente) et déclencheurs de `Selector` à 32 px
    (modèle du composeur, métrique/modèle du classement, section des Réglages,
    persona du playground, tâche de la recherche) sous 1024 px ; la ligne
    d’outils du composeur tient à 320 px (écart de 8 px entre trombone et
    sélecteur, bouton d’envoi aligné à droite).
  - **Historique** : dialogue plein écran sur téléphone/tablette et fenêtres
    courtes (< 500 px), liste dimensionnée sur l’espace restant (paysage
    844×390 : ~232 px au lieu de 133 px), actions 36 px, stacking des lignes
    inchangé ; les fenêtres desktop hautes gardent le dialogue de 560 px.
- **Retour de copie, états IA et graphique d’usage accessibles (23/12/2026)** :
  - **Copie → coche unifiée** : tous les boutons « Copier » applicatifs passent
    par `CopyButton` — bascule icône copie → coche pendant 1,4 s dans un
    emplacement fixe (aucun saut de mise en page), libellé accessible
    « Copié » et annonce polie unique ; l’échec conserve le toast ou la
    bannière existants. Les toasts de succès redondants de FileCard, LogsPanel
    et KeysContent sont retirés.
  - **États « en cours » → « terminé »** : la rotation des verbes de
    `ThinkingIndicator` et le passage « Réflexion en cours… N s » →
    « A réfléchi N s » de `ReasoningBlock` s’échangent en fondu/glissement
    court (largeur du verbe stabilisée par un gabarit, pastille repliée en
    douceur), sans toucher à l’orbe, à la vague de lettres ni au repli
    automatique. Les badges de la barre latérale (demandes en attente, file
    admin, notifications) font un léger pop à chaque hausse au-dessus de
    l’état initial, pas sur un poll inchangé.
  - **Accueil — graphique d’utilisation accessible** : le graphique « Mon
    utilisation — aujourd’hui » expose un curseur unique au survol, au toucher
    et au clavier (flèches, Home/End, Échap) avec croix et infobulle HTML
    positionnée au-dessus ou à côté du point (heure et tokens localisés,
    bornée aux bords dès 320 px) ; une seule tabulation, anneau de focus
    visible, résumé, consignes, table horaire masquée et annonces `aria-live`
    pour les lecteurs d’écran. Le rendu au repos et les thèmes sombre/clair
    restent inchangés ; seule une courte apparition de l’infobulle est animée,
    coupée sous `prefers-reduced-motion`. Sans nouvelle dépendance ; la
    géométrie et la navigation pures sont couvertes par 18 tests.
  - `prefers-reduced-motion` est respecté partout ; 28 tests unitaires
    ajoutés (copie, états, badges, échange de libellés, graphique).
- **Confidentialité (dépôt public)** : retrait d’un chemin local personnel cité
  dans un commentaire de `ReasoningBlock.tsx` (captures de référence désormais
  mentionnées comme conservées hors dépôt) ; aucun autre chemin personnel ni
  nom/e-mail personnel manifeste dans les commentaires du dépôt suivi. Le
  chemin reste présent dans les commits antérieurs (pas de réécriture
  d’historique). Aucun changement fonctionnel.
- **Interface responsive — audit téléphone et tablette (22/12/2026)** : audit
  visuel de la plateforme (320, 360, 390, 768, 820, 1024, 1280, 1366, 1440 et
  1920 px, plus paysage 844×390, thèmes sombre et clair, interface FR et EN)
  et correction des défauts mesurés, sans nouvelle dépendance et sans
  redémarrage de modèle :
  - **Navigation** : barre latérale remplacée par la barre supérieure et le
    tiroir jusqu'à 1024 px (au lieu de 768 px) ; la tablette 768 gagne toute la
    largeur au lieu de laisser 508 px à la page. Les seuils `useIsNarrow` et
    CSS suivent le même point de rupture, donc le paysage 844×390 utilise
    aussi les dispositions compactes.
  - **Playground** : actions du header en icônes seules sur mobile ; sélecteur
    de modèle tronqué dans le composer au lieu de déborder ; onglets de
    conversation tronqués avec bouton de fermeture visible ; ligne
    Snippets/Compétences/Contexte qui tient sur l'écran ; cartes de fichier avec
    actions sous le titre ; historique en pleine largeur (actions dessous) et
    hauteur bornée en paysage.
  - **Classement, recherche, mémoire, réglages, utilisateurs** : métrique en
    liste déroulante sur mobile et en-tête « Rang » sur une ligne ; champ de
    recherche pleine largeur et badges qui passent à la ligne ; lignes
    d'import et d'actions qui passent à la ligne ; métriques du compte en
    grille 2×2 ; tableau des utilisateurs à largeurs de colonnes explicites
    (950 px, sans défilement à 1280 px) avec défilement horizontal sur
    téléphone.
  - **Copie OCR** : « Choisis une image puis lance l'extraction. » (le
    « à gauche » n'avait plus de sens une fois les colonnes empilées).
  - **Réglages et tiroir mobile** : ouvrir les réglages, la recherche rapide ou
    les notifications depuis le tiroir le referme (Échap ne révèle plus le
    tiroir) ; à 320 px, MCP, Compétences et Clés API ne débordent plus, la
    grille du compte reste en 2×2 et l'aperçu de code d'une carte fichier
    défile horizontalement.
  - Vérifié : `tsc --noEmit`, `eslint --max-warnings 0`, 86 tests, build et
    smoke verts ; aucun débordement horizontal de page sur les 12 pages aux
    largeurs 360, 390, 768, 1440 et 1920 px, ni en paysage 844×390. Captures
    d'audit conservées hors dépôt (compte de démonstration).
- **Fenêtre de maintenance — 22/12/2026 (21:10–21:16 CET, accord explicite de
  l’opérateur)** :
  - **Runner** : binaire `vllm-runner` reconstruit depuis `master` (drapeau
    `--vllm-035` + refus des pseudo-drapeaux de binaires sur `vllm-docker`/`ocr`)
    et installé ; ancien binaire conservé dans
    `/root/backups/vllm-runner-pre-vllm035`. NemoChonk arrêté proprement
    (`/stop`), runner redémarré, puis NemoChonk relancé.
  - **NemoChonk relancé sur llama.cpp `e251ff1f`** (1.2.0-dev, build 661) :
    chargement ~60 s, `n_slots = 4, n_ctx_slot = 524288`, 4 × 512k,
    `auto-model` et route nommée 393216/131072, smoke vert ; pid `2749736`.
    L’ancien binaire `cecd421` reste dans `build-cecd421-bin/` pour rollback.
  - **vLLM 0.35.0 activé en option** (`--vllm-035`) : premier lancement sur
    GB10 échoue en warmup FlashAttention-2 (`CUDA error: the provided PTX was
    compiled with an unsupported toolchain`, driver 580.178.04 / CUDA 13.0) ;
    avec `--attention-backend TRITON_ATTN`, Qwen3-0.6B démarre, répond et sert
    `/v1/models` (modèle de test supprimé ensuite). 0.32 reste le défaut ;
    vLLM 0.34 inchangé. Le lancement de test a aussi confirmé le refus HTTP 400
    de `--vllm-035` sur `vllm-docker`.
  - **Toujours différés** : ExLlamaV3 1.7.5 + TabbyAPI (aucun modèle exl3
    présent au catalogue, TabbyAPI à 1483 commits d’écart et patch local à
    rejouer : mise à jour non vérifiable sans poids exl3), reconstructions des
    sidecars CUDA, `rsa` 0.9.10 (majeure `sqlx` 0.9.1 à faire à part).
- **Sécurité npm — `domutils` (Astryx CLI)** : l’upgrade Astryx 0.7.33 a fait
  apparaître trois alertes Dependabot sur `domutils` 3.2.2/4.0.2
  (GHSA-pvqx-4ghw-x6gp, GHSA-qx47-vpjg-465w, GHSA-42h4-gpjh-8xhf — toutes
  corrigées en 4.1.0), tirées par `htmlparser2`/`css-select` dans la chaîne de
  développement `@astryxdesign/cli → linkedom`. Ajout d’un override
  `domutils: ^4.1.2` (4.1.2 résolu, arbre dédupliqué) ; CLI Astryx, `tsc`,
  `eslint`, 86 tests et build de production verts. Développement uniquement.
- **Deuxième passe de dépendances — 2026-12-22 (soir)** : reprise des reports
  de la passe du matin.
  - **Images et bases** : `postgres:15-alpine` re-piné (image du 2026-12-16,
    PostgreSQL 15.20 vérifié), `searxng` 2026.12.22-3d7dbb6a3 et `crawl4ai`
    0.9.6 ; Dockerfiles `node:26-slim` (2026-12-19), `rust:1.100` (2026-12-19)
    et `debian:bookworm-slim` (2026-12-18) re-pinés. `Dockerfile.portal-rs`
    plafonne désormais `CARGO_BUILD_JOBS=4`, comme le heap du build frontend :
    un build release ne doit pas pousser le modèle servi dans le swap.
    Frontend et portal-rs reconstruits/redéployés, Postgres/SearXNG/crawl4ai
    recréés ; smoke et parcours web search verts. Les bases CUDA 13.0.3
    `ubuntu22.04` sont déjà à jour ; la base `ubuntu24.04` de `decisions-d1`
    (pin `760753ab` → `76f46f3e`) attend une reconstruction de son image.
  - **Design system** : Astryx 0.7.25 → **0.7.33** (`allowScripts` mis à jour,
    aucun codemod requis) ; `tsc`, `eslint --max-warnings 0`, 86 tests et build
    de production verts. **TypeScript 7.1.2 testé** : `tsc --noEmit` passe,
    mais `eslint-config-next` (typescript-eslint) plante à l'import sous TS 7 ;
    retour à 5.9.3, la majeure reste bloquée en amont.
  - **vLLM 0.35.0 préparé** : venv `/root/venvs/vllm-035` (torch 2.14.0, import
    et `vllm --version` = 0.35.0 vérifiés), drapeau `--vllm-035` ajouté au
    runner et `VLLM_BIN_035` dans `/etc/vllm-runner/paths.env`. Le drapeau est
    explicitement refusé pour `vllm-docker` et `ocr`, qui ne résolvent pas les
    drapeaux de binaire (retiré aussi de l'allow-list OCR). **Non activé** : le
    runner en service ne connaît le drapeau qu'après redémarrage — ce qui
    tuerait le modèle servi ; l'activation demande une fenêtre de maintenance
    explicite.
  - **Toujours différés** : ExLlamaV3 1.7.5 + TabbyAPI (1483 commits d'écart,
    patch local à rejouer, activation avec un modèle exl3 donc arrêt du modèle
    servi), reconstructions des images sidecars CUDA, et `rsa` 0.9.10
    (sqlx 0.9.1 utiliserait rsa 0.10, mais c'est une majeure sqlx à traiter
    dans un PR dédié).
- **Veille et mises à jour des dépendances — 2026-12-22** : première passe
  hebdomadaire documentée dans [`docs/operations.md`](docs/operations.md)
  (section « Weekly dependency pass ») et planifiée chaque lundi matin.
  - **npm** : `next` 16.5.1 → **16.5.3** et `eslint-config-next` 16.5.1 →
    **16.5.3** (mineurs/correctifs ; `npm ci`, `tsc`, `eslint --max-warnings 0`,
    86 tests et build de production verts, `npm audit` : 0 vulnérabilité).
    `@astryxdesign/*` 0.7.32 et TypeScript 7.1.2 restent volontairement en
    dehors (design system à monter à la main, majeure TypeScript bloquée par la
    politique Dependabot).
  - **Rust** : 12 crates mis à jour dans `portal-rs` (dont `tokio` 1.55.0,
    `zip` 9.10.1, `openssl` 0.10.83, `hyper-rustls` 0.27.11) et 4 dans
    `vllm-runner-rs` ; 273 tests backend et tests runner verts, clippy sans
    erreur. L'alerte Dependabot `rsa` 0.9.10 (RUSTSEC-2023-0071) reste ouverte
    mais documentée : elle vient de l'option `sqlx-mysql` inactive et du backend
    `rust_crypto` de `jsonwebtoken` ; elle exige une clé privée (déchiffrement)
    et n'est pas exploitable ici — la sortie propre demande `jsonwebtoken`
    12/`aws_lc_rs` ou `sqlx` ≥ 0.9, hors de cette passe.
  - **Outils d'analyse** : `ruff` 0.17.7 → **0.17.8**,
    `shellcheck-py` 0.11.0.1 → **0.12.0.1** ; le nouveau shellcheck signalait
    SC2337 dans `systemd/image-recreate.sh`, corrigé (`<<<` au lieu du pipe).
    GitHub Actions déjà à jour (`checkout` v7.0.1, `setup-node` v7.2.0).
  - **LiteLLM** : image `ghcr.io/berriai/litellm` 1.113.5 → **1.114.2**
    (digest `bbd6a421…`, 2026-12-19) ; les 9 nouvelles migrations Prisma
    (269 → 278) ont été vérifiées sur un clone de la base avant bascule, avec
    `dgx_inflight` 1 ligne pendant / 0 après (chat et streaming), modèles
    persistés, `reasoning_content` et SpendLogs OK. L'image signale en
    avertissement non bloquant une migration destructive
    (`20261210013000_restore_daily_team_spend_key`) en attente de heartbeats.
  - **llama.cpp** : build par défaut `/root/llama-cpp-new` passé de `cecd421`
    à **`e251ff1f`** (1.2.0-dev, build 661, 2026-12-22) ; ancien binaire
    conservé dans `build-cecd421-bin/`. Le processus NemoChonk en cours reste
    sur `cecd421` jusqu'à sa prochaine relance (aucun redémarrage du modèle).
  - **Différés, à traiter dans une fenêtre de maintenance** : vLLM **0.35.0**
    (venvs 0.33/0.34 installés ; une nouvelle version exige un drapeau runner
    et un redémarrage du runner, donc du modèle), ExLlamaV3 **1.7.5**
    (1.5.3 compilé) et TabbyAPI (commits du 20/12, patch local à réappliquer),
    images de base/sidecars et images compose (`postgres`, `searxng`,
    `crawl4ai`), `@astryxdesign/*` 0.7.32.
- **NemoChonk Nano 95B A7B (Mistral 5) — Uncensored Q4_K_M, vision, 4 × 512k
  (384k in / 128k out)** : nouveau modèle au catalogue
  `nemochonk-nano-95b-a7b-unc-q4km` (`local:nemochonk-nano-95b-a7b-unc-q4km`),
  servi à la place de qwen4 (qui reste au catalogue, relançable). GGUF
  `AtomicChat/NemoChonk-Nano-95B-A7B-Uncensored-GGUF` Q4_K_M en deux shards
  (59,05 Go) + projecteur BF16 (3,38 Go), SHA-256 vérifiés ; llama.cpp mis à jour
  de `59b7165` à `cecd421` (build 508, support `nemochonk` et DFlash2), template
  officiel `mistralai-NemoChonk.jinja` installé. Réglage final :
  `--ctx-size 2097152 --parallel 4 --n-predict 131072` → **4 sessions privées de
  524 288** (384k entrée / 128k sortie annoncés), `--mmproj`, `--jinja`,
  `--flash-attn on` (lancé d'abord en 4 × 256k / 192k-64k le matin, passé en
  4 × 512k / 128k le soir à la demande de l'opérateur). Le contexte coûte
  **10 Kio par token et par session** (8 couches d'attention MQA + 8 indexeurs),
  soit ~20 GiB pour 4 × 512k ; mesuré après relance : chargement ~56 s,
  21,5 GiB disponibles moteur prêt, 16,0 GiB avec sessions actives et ~4,6 GiB
  de RSS hôte/cache de prompts, et **~10,5–11,5 GiB dans le pire cas** quand le
  cache de prompts atteint son plafond de 8 GiB — la marge de 10 Go demandée
  tient, avec ~1–2 Go de marge seulement. Quatre requêtes parallèles :
  1,38–1,54 s chacune, 17,3–21,4 tok/s par slot, 4 slots occupés ; texte 1,09 s
  et vision 2,16 s (couleurs lues correctement) pendant une génération longue ;
  préremplissage ~550–720 tok/s (un prompt de 384k tokens représente ~9–12 min).
  **DFlash non activé** : aucun drafter DFlash/DFlash2 NemoChonk n'existe (et
  les poids AtomicChat n'ont pas de tête MTP) ; le chemin DFlash2 de llama.cpp
  est présent, les flags `--spec-*` restent à exposer dans le runner quand un
  drafter sortira. Voir [`docs/operations.md`](docs/operations.md).
- **LiteLLM — capacités des routes après un lancement** : une route enregistrée
  pendant le chargement du moteur (avant que `/props` ne réponde) gardait
  `supports_reasoning: false` et une liste d'efforts vide une fois le modèle en
  service — la route nommée grisait le bouton Raisonnement alors
  qu'`auto-model`, réenregistré plus tard, était correct. La comparaison couvre
  désormais vision, raisonnement et niveaux d'effort ; la route nommée et
  l'alias sont rafraîchis dès que le moteur annonce ses capacités (et au
  démarrage du portail).
- **Badge « Admin » et notifications après traitement d'une demande** :
  - une demande traitée ne laisse plus le compteur en attente affiché jusqu'à
    30 s : le compteur latéral est rafraîchi immédiatement après l'action,
    ainsi qu'au retour de focus et à la navigation ;
  - un administrateur qui traite **sa propre** demande de budget ou de modèle
    ne se notifie plus lui-même (notification in-app et e-mail) : c'était la
    source d'un badge de notification « 1 » impossible à expliquer une fois la
    demande rejetée. Le journal d'audit conserve l'action.
- **Administration — accès aux demandes en attente** : le bandeau « Ouvrir les
  demandes » de la vue d'ensemble changeait l'URL (`?tab=requests`) sans changer
  d'onglet ; il bascule désormais réellement sur **Demandes**. Un lien direct
  `/admin?tab=requests` met aussi l'onglet en phase avec l'URL. Le parcours e2e
  admin couvre ce clic lorsqu'une demande est en attente.
- **Réactivité des pages et de l'API** : profilage sur une instance isolée (même
  code, même base copiée, mêmes services) avant/après. Les réponses restent
  inchangées, à l'exception du détail signalé pour `/api/settings` :
  - `GET /api/modelhealth` (sondé chaque seconde par l'accueil) : le client
    HTTP est partagé — il en construisait deux par appel, ~30 ms chacun — et
    `/metrics` et `/slots` partent en parallèle. À froid : 91,7 ms → 4,2 ms en
    médiane locale (112–150 ms en production avant).
  - `GET /api/home` à froid : 246,9 ms → 116,7 ms en médiane. Les sondes du
    runner et des sidecars, la santé du moteur, l'enveloppe LiteLLM, les
    réglages et les lignes de l'accueil sont lus en parallèle au lieu d'être
    attendus l'un après l'autre ; le client LiteLLM de l'enveloppe est partagé.
  - `GET /api/settings` : 1 785 002 → 76 860 octets (40,5 → 24,7 ms en médiane).
    La liste `skills` ne transporte plus les `instructions` : la page ne les
    lisait pas, et 87 compétences importées pesaient 1,66 Mo à elles seules. Le
    navigateur charge une compétence (instructions + fichiers) à la demande par
    `GET /api/skills/:id`. Les lectures indépendantes partent ensemble et
    l'histogramme d'activité de 182 jours (scan PostgreSQL, ~30 ms) est gardé
    60 s par vue.
  - `GET /api/skills` : le compteur de fichiers exécutait une requête par
    compétence (87 requêtes pour le pack complet) ; une sous-requête corrélée
    les calcule en une passe : 14,8 ms → 5,6 ms, réponse identique.
  - Administration : `user_consumption` (source de `/api/admin`,
    `/admin/consumption` et `/api/admin/users`) réutilise le client HTTP partagé
    et interroge LiteLLM et PostgreSQL en parallèle ; `runner_logs` et
    `admin_sidecar_logs` aussi. `/api/admin` 151 → 68 ms, `/admin/consumption`
    93 → 54 ms, `/api/admin/users` 104 → 63 ms, `/admin/runner/logs` 33 → 2,7 ms ;
    les pages `/users` et `/admin` gagnent ~100–150 ms de TTFB.
  - Playground : les titres des conversations étaient déjà rendus par le
    serveur, mais la page retéléchargeait la liste complète (~111 Ko) et les
    compétences (~78 Ko) à chaque arrivée. Elle s'appuie désormais sur le seed
    (les messages d'une conversation ouverte sont chargés à la demande, y
    compris pour un lien `?conv=`) et ne charge `/api/skills` qu'à l'ouverture
    du menu « / ».
  - Prefetch de Next.js : mesuré, désactiver le prefetch automatique des liens
    de navigation ralentit les clics de 100 à 300 ms (par exemple `/request`
    110 → 434 ms, `/ranking` 568 → 869 ms) pour ~20 requêtes de métadonnées en
    moins par page ; il est donc conservé tel quel.
- **Connexion — latence réduite sans toucher aux contrôles** : le coût restant
  est celui de l'annuaire et du fournisseur d'identité, pas celui du portail.
  Côté local, le `scrypt` stocké (`N=32768, r=8, p=1`, ~60 ms) reste la borne
  volontaire ; l'écriture des compteurs d'échec, de la source, du registre et de
  la session tient désormais en **une transaction**, le contrôle CSRF et le
  « déjà connecté » partagent **une lecture** de session, et la vérification de
  session de chaque requête lit registre et état du compte en **un seul
  SELECT** (au lieu de six). Mesuré : ~61 ms p50 côté portail pour une connexion
  locale (impossible à descendre sous ~50 ms sans affaiblir le hachage).
  Côté LDAP, le hachage factice des noms sans compte local tourne toujours, au
  même coût, mais **en parallèle** de la liaison d'annuaire (pool bloquant) :
  la réponse coûte `max(KDF, bind)` au lieu de leur somme ; la liaison
  Authentik (~1,7–2,9 s) reste dominante. Côté SSO, les métadonnées OIDC et le
  JWKS sont mis en cache **5 min** (une requête réseau chacun, ~120–220 ms et
  ~150–200 ms), un `kid` inconnu ou une signature refusée avec une clé en
  cache force un rafraîchissement immédiat (rotation de clé, y compris à `kid`
  identique ou absent) et une découverte non-2xx ou incomplète n'est jamais
  mise en cache ; l'identité
  résolue garde son cache d'une heure, rafraîchi en échec fermé. Mesuré sur
  harnais : callback SSO ~615 ms → ~215 ms après premier passage (premier
  passage ~685 ms → ~511 ms), `/login/sso` ~127 ms → ~2 ms une fois les
  métadonnées en cache. La page de connexion n'appelle plus `/api/csrf`
  qu'une fois (le fournisseur de jeton partagé), ne relance plus
  silencieusement un POST refusé en 400, et suit le 302 en `redirect:"manual"`
  sans GET `/` suivi ni `/api/whoami` intermédiaire ; le `next` validé est
  conservé (y compris après la 2FA), réencodé en ASCII pour le `Location`
  (chemin accentué → `%C3%A9`) et remplacé par `/` s'il contient un caractère de
  contrôle ou sort du site, avant toute ouverture de session. CSRF, révocation de session, rôle relu en
  base, journal d'audit, verrouillage après six échecs, validation
  `state`/`nonce`/`redirect_uri` et attributs de cookie sont inchangés.
- **Classement — bascule de période instantanée** : le classement ne relit plus
  tous les `LiteLLM_SpendLogs` à chaque changement de période. Un rollup
  (`ranking_rollup`, buckets horaires UTC) et une table de frontière exacte
  (`ranking_events`) sont maintenus par trigger dans la base LiteLLM, avec
  auto-installation, rattrapage initial reprenable par tranches d'une heure
  (sans bloquer les écritures LiteLLM) et vérification périodique ; les objets
  sont créés dans le schéma de `LiteLLM_SpendLogs` et les lignes de rollup
  réduites à zéro sont supprimées. Le calcul direct reste le repli et la
  référence de parité. Les bascules
  Jour/Semaine/Mois/Année/Tout passent de ~0,06–10 s à ~10–20 ms (p95 ≤20 ms),
  à sémantique identique (métriques, groupes, filtre modèle, tendance/delta,
  coût/cache, anonymat, quotas admin, fuseau local).
- **Dépendances — RSA 0.10** : `rsa` passe de 0.9 à 0.10 (RustCrypto) :
  exponentiation modulaire à temps constant (`crypto-bigint`), rejet implicite
  PKCS#1 v1.5, zéroisation des paramètres secrets et composants privés retirés
  des sorties `Debug`. La vérification WebAuthn RS256 utilise désormais
  `rsa::PublicKey` construit depuis des `BoxedUint` et le `Sha256` réexporté par
  `rsa` (digest 0.11), sans changer `sha2` 0.10 pour les autres usages ; tests
  RS256 ajoutés (clé COSE et certificat d'attestation).
- **Vision — LiteLLM annonce à nouveau `supports_vision`** : le modèle servi et
  `auto-model` acceptaient déjà les images (le playground les envoyait), mais
  `/model/info` et `/model_group/info` annonçaient `supports_vision: false` pour
  eux : les clients qui lisent ces métadonnées masquaient donc leur pièce jointe
  image. L'enregistrement LiteLLM déduit désormais `supports_vision` des
  arguments de lancement, comme la bascule d'image du playground ; les routes
  du modèle déjà en service et d'`auto-model` sont rafraîchies au démarrage du
  portail, sans relancer le modèle servi. Vérifié : `auto-model` et le modèle
  courant annoncent `supports_vision: true`, et une image envoyée à
  `POST /v1/chat/completions` (comme depuis le playground) reçoit bien la
  réponse du modèle.
- **Classement — graphes visibles au réveil** : la page s'ouvre désormais sur la
  **semaine** au lieu du jour. Juste après minuit, la vue « Jour » n'avait
  aucune ligne tant que la première requête n'était pas arrivée : les graphes
  de comparaison (tendance par compte, carte d'activité, évolution) disparaissaient
  et l'écran affichait « Aucune consommation sur cette période. », comme un
  classement cassé. Le jour reste accessible en un clic ; quand il est encore
  vide, son message dit explicitement « aucune consommation aujourd'hui » et
  renvoie vers la semaine, le mois ou tout. Un onglet laissé ouvert se rafraîchit
  lorsqu'il revient au premier plan, pour ne pas conserver un classement vide
  après l'arrivée de la consommation.
- **Compétences — packs volumineux** : un import (Git ou `.zip`) et un compte
  peuvent désormais porter jusqu'à **100 compétences** au lieu de 50, de quoi
  importer en une passe un bundle Claude Code complet comme **Claude-BugHunter**
  (87 skills) via `Settings → Skills → Depuis Git` (dépôt + dossier `skills`).
  Le catalogue transmis au modèle (`use_skill`) reste **complet** au-delà de
  6 000 caractères : les descriptions sont raccourcies à la juste mesure au lieu
  de couper la fin de la liste, et la bannière d'import résume les longues
  listes. Le plafond renvoyé par `/api/skills` suit la même constante ; les
  garde-fous d'archive (25 Mo, 96 Mo décompressés, 5 Mo et 200 fichiers par
  compétence) sont inchangés.
  Les grosses compétences ne sont plus tronquées à 40 000 caractères lorsqu'elles
  sont chargées par l'outil `use_skill` : le résultat de l'outil va jusqu'à
  110 000 caractères, la réinjection finale jusqu'à 240 000 (une compétence
  complète + un fichier de référence de 100 000 caractères), et `read_skill_file`
  lit un fichier de référence jusqu'à 100 000 caractères (de quoi couvrir
  `osint-methodology` et ses références). Les résultats des autres outils
  (recherche web, fichiers) gardent leurs plafonds.
  Au-delà de 20 compétences activées, l'armement automatique du playground ne se
  déclenche plus sur deux mots communs (qui faisaient armer les outils pour une
  question sans rapport, ex. « red »/« out ») : un nom de compétence explicite ou
  deux mots réellement distinctifs (≤ 5 % des descriptions) sont requis ; les
  petits ensembles gardent la règle historique.
- **Classement — prix du cache** : le coût de référence facture désormais les
  tokens lus dans le cache et les tokens écrits dans le cache à leurs propres
  tarifs par million de tokens (`ranking_price_cache_read` et
  `ranking_price_cache_creation` dans **Admin → Config → « Classement »**,
  surcharge par modèle dans **Admin → Modèles** ; migration
  `0003_model_cache_prices.sql`). Les réponses `/api/admin` (`ranking_prices`,
  `model_cfgs`) et `/api/ranking` (`prices`) gagnent des champs optionnels ; les
  tarifs cache laissés vides retombent sur le prix d'entrée, donc le montant
  existant ne bouge pas. Les routes LiteLLM déclarent
  `cache_read_input_token_cost` et `cache_creation_input_token_cost` à 1/token :
  le budget en tokens continue de compter chaque token une seule fois.

## 2026-11-28 — grand nettoyage : code mort, doublons, dépendances, sécurité

Six pull requests empilées, une par phase, **aucune fusionnée automatiquement**. Le détail
complet et la checklist de test manuel sont dans [`CLEANUP_REPORT.md`](CLEANUP_REPORT.md).

- **Code mort** : 14 copies d'un même helper d'epoch → une, six `take()` → une, quatre
  handlers d'historique média → un, onze crates et deux paquets npm retirés, un fichier
  `docs/rust-routes.md` qui décrivait l'application Flask supprimée, cinq SVG de démarrage
  Next, un générateur de favicon jetable. Les **seize `#![allow(unused_imports)]`** qui
  masquaient cette accumulation sont partis aussi.
- **Doublons** : `lib/i18n.tsx` (2 313 lignes) éclaté en 14 modules de domaine + une entrée
  de 16 lignes ; `PlaygroundPage.tsx` 2 570 → 2 193 lignes, sans déplacer un seul état ni
  effet ; `AskQ`, `JobStatus` et la base de `RunningModel` réunis dans `lib/shared-types.ts`
  — sans élargir l'union d'aucune page.
- **Dépendances** : sept paquets npm mis à jour dans leur majeure (dont les trois du design system 0.7.17),
  69 paquets Cargo, `actions/setup-node` 7.1.0, et `decisions-d1` ajouté à la surveillance
  Dependabot. Ce qui n'a pas été touché, et pourquoi, est dans le rapport (Next.js modifié,
  React, katex, TypeScript 7, images CUDA/GPU, épingles Python).
- **Sécurité** : audit scopé sur le code qui avait changé depuis le précédent, artefacts
  validés par les deux validateurs du skill. **Quatre constats corrigés** — dont le saut de
  la passerelle (donc du budget) par les pièces jointes de `/api/decisions/run` — et **quatre
  trous réels réparés sur la machine** : le conteneur LiteLLM exposé à internet détenait
  encore `RUNNER_TOKEN`, le pare-feu hôte était tombé après un redémarrage de netbird,
  `runtime/validation` était en 0777, et le filtre OCR→portail n'était pas posé.
- **Application en fonctionnement** : mesurée sur une instance locale isolée (aucune requête
  sur la production) — en-têtes complets, cookie `HttpOnly`/`Secure`/`SameSite`, CSRF
  appliqué, 401/403 corrects, aucune énumération de comptes, aucune fuite d'erreur.
## 2026-11-28 — nettoyage : code mort, dépendances inutiles, documentation périmée

Phase 1 du grand nettoyage. Rien ne change pour l'utilisateur : mêmes routes côté
portail, mêmes variables d'environnement, mêmes noms de services.

- **Quatre crates retirées de `portal-rs`** (`serde`, `tower`, `clap`, `tokio-test`,
  zéro référence) et **huit de `vllm-runner-rs`** (`serde`, `tower`, `tower-http`,
  `tracing`, `tracing-subscriber`, `anyhow`, `thiserror`, `clap`).
- **`sharp` et `@types/katex` retirés du frontend** (importés nulle part ; `katex`
  fournit ses propres types, `sharp` reste installé via Next) ; `@astryxdesign/cli`
  passe en `devDependencies` (outil de build, jamais importé).
- **Code mort supprimé** : `h3_graph` (appelé par ses seuls tests, désormais pointés
  sur `h3_graph_with`), `EngineCaps::vision` (écrit, jamais lu), le test factice
  `it_works`, les statics `ENV_FLAGS`/`VLLM_BIN_FLAGS`/`BIN_FLAGS`, `log_tail`,
  `busy`, `stale()`, `RunLog::is_open`, `Config.sudo` et le paramètre `model_env`
  jamais lu — plus les **seize `#![allow(unused_imports)]`** qui masquaient cette
  accumulation (aucun import inutilisé ne restait derrière).
- **`CRITICAL_FREE_GIB` est enfin lu** : la variable documentée était parsée puis
  ignorée, le garde-fou utilisant la constante 2.0. Même valeur par défaut, donc
  comportement identique tant que l'opérateur ne la règle pas.
- **Suppression d'une exception oubliée** : le modèle Nemotron retiré du catalogue
  restait dans `TRUST_RC_MODELS`, la seule liste qui laissait un modèle de CHAT
  passer `--trust-remote-code`.
- **Route interne supprimée** : `POST /models/download/clear` sur le runner (Bearer),
  sans appelant dans le portail ni dans l'interface.
- **Documentation** : `docs/rust-routes.md` (inventaire de l'ancienne application
  Flask, 22 modules disparus) supprimé ; chemins périmés corrigés dans
  `rust-migration.md`, `ci.md`, `operations.md`, `troubleshooting.md` ; le README
  dit maintenant ce que le code fait (ports en loopback, décision d1-3B).
- **Divers** : le contexte de build Docker ne transporte plus `.next` (1,2 Gio), ni
  `secrets/`, `runtime/`, `searxng/` ; le patch TabbyAPI sort du répertoire
  `vllm-runner/` (qui ne contenait plus de runner) ; le générateur de favicon
  jetable est supprimé ; une erreur silencieuse de Real-ESRGAN est désormais
  journalisée et exposée dans `/health`.
## 2026-11-28 — une voix légère : le 0.6B cloné à partir d'une référence

L'opérateur juge le 1.7B fine-tuné trop lourd. Le sidecar accepte maintenant un
**échantillon de référence** (`QWEN_TTS_REFERENCE_WAV`) : le modèle de base clone le
timbre sans fine-tune, et `/api/speak` (le mode vocal du playground) marche avec lui.

Mesuré sur cette machine, même phrase :

| | 1.7B fine-tuné | **0.6B + clonage** |
|---|---|---|
| mémoire du conteneur | 2,9 Gio | **1,9 Gio** (GPU ~6,3 Gio contre ~10) |
| « Me revoilà » | 2,1 s | 3,4 s |
| RTF | ~0,85 | ~1,0 |

Trois pièges rencontrés, tous dans le code :

1. **La langue du clonage doit être un NOM** (« french »), jamais un code ISO ni
   `None` : passée telle quelle, la génération partait à l'aveugle et mettait
   **plusieurs minutes** sur une phrase (mesuré). Le chemin de clonage mappe
   désormais comme `/clone`.
2. **L'échantillon de référence doit être COURT.** 18,2 s faisaient 6,9 s par phrase ;
   6 s donnent 3,4 s pour le même timbre. Le script préfère `ref6.wav` à `ref24.wav`.
3. **Mettre le prompt de clonage en cache bloque la génération** (4 min, CPU à 100 %) :
   construire le prompt par phrase coûte ~2 s et marche toujours — ce chemin reste.

Le catalogue sème les **deux** voix (« 0.6B, clonée » et « fine-tuné 1.7B »), chacune
avec son bouton **Lancer**. Le 0.6B passe par une correspondance que le runner installé
connaît déjà : il se lance donc **sans redémarrer le runner** (le fine-tuné, lui, attend
le binaire recompilé).
## 2026-11-27 — la voix ne se lançait plus : CDI NVIDIA périmée + catalogue voix vide

Signalé par l'opérateur : « je n'arrive plus à lancer le modèle de voice avec ma
voix ». Deux causes distinctes, mesurées.

1. **La spécification CDI de NVIDIA était périmée.** `nvidia-cdi-refresh.path` ne
   surveille que `/lib/modules/*/modules.dep` ; une mise à jour du pilote remplace
   `libnvidia-egl-wayland.so.1.1.23` par `.1.1.24` sans toucher ce fichier. Le CDI
   continuait donc de nommer la version disparue, et **tout** conteneur `--gpus all`
   mourait à la création (`failed to fulfil mount request: open …libnvidia-egl-wayland.so.1.1.23`).
   Le conteneur `voice` était `Exited (127)`, l'ASR aussi. Régénérer la spec
   (`nvidia-ctk cdi generate`) répare ; le dépôt livre maintenant un drop-in qui fait
   surveiller aussi les bibliothèques du pilote, et `install.sh` l'installe.
2. **Le catalogue voix n'était jamais semé.** La table, la page et la route
   `/admin/voice/catalog/launch` existaient, mais `voice_configs` restait vide : la
   zone affichait « aucun modèle » et le seul bouton disponible était le « Démarrer »
   générique (un `docker start`), qui ne peut pas choisir de moteur et n'existe plus si
   le conteneur a été supprimé. `voice_catalog::ensure_table` sème désormais
   « Ma voix (fine-tuné) » → `custom-qwen-tts` comme le fait `image_catalog` pour
   l'image : la carte apparaît au premier chargement de la page, avec son bouton
   **Lancer** qui repasse par le script de recréation de la voix fine-tunée.
## 2026-11-26 (nuit) — audit de sécurité complet : 6 constats corrigés et la carte « Voix » liste chaque entrée du
catalogue avec son bouton **Lancer** — le bouton icône, lui, reste un `docker start` :
il ne peut pas choisir de moteur, ni recréer un conteneur supprimé. Le sidecar
annonce enfin `custom-qwen-tts` quand le fine-tune est chargé, au lieu du nom du
modèle de base (« Qwen3-TTS-12Hz-1.7B-Base »).

Audit de source complet (15 unités de couverture, chasse puis vérification
indépendante par un second agent pour chaque constat). Les six failles confirmées sont
corrigées ici ; les dix hypothèses qui dépendent d'un fait de déploiement restent
documentées dans `run-3/NEEDS-VALIDATION.md`, sans sévérité.

1. **Le SSO contournait la double authentification** (`handlers/sso_routes.rs`) : la
   porte mot de passe refuse de créer une session tant qu'une passkey est active, la
   porte SSO ne lisait jamais `user_security` — un mot de passe d'annuaire suffisait
   pour un compte protégé par clé. La même requête est maintenant faite avant
   `apply_session`, avec un refus explicite (`/login?refused=passkey`).
2. **Le conteneur LiteLLM, exposé à internet, détenait `RUNNER_TOKEN`**
   (`docker-compose.yml`) : oubli du passage à `MEDIA_TOKEN`. Il pouvait arrêter le
   modèle servi, effacer des poids et lancer l'OCR avec `--trust-remote-code`. La
   variable est retirée ; `MEDIA_TOKEN` reste son seul secret interne.
3. **Le budget de décompression des ZIP était contournable** (`skillstore.rs`) : il
   n'était incrémenté que pour les entrées décodables en texte, donc des entrées
   binaires forçaient des gigaoctets de deflate synchrone à budget nul. Les octets
   réellement gonflés sont désormais comptés **avant** le décodage, et la somme des
   tailles déclarées sature au lieu de déborder (contournement ZIP64).
4. **Le verrou GPU de la voix était relâché pendant la génération**
   (`voice-qwen/server.py`) : `asyncio.wait_for` annule le futur, pas le thread, donc
   au timeout de 240 s le verrou tombait et la génération continuait. Le verrou est
   un `threading.Lock` **acquis dans le worker**, et `/tts` découpe le texte comme
   `/clone` au lieu d'une séquence unique de 3000 caractères.
5. **Le conteneur de décision tournait du code tiers avec le cache HF du runner en
   écriture** (`systemd/d1-decisions.service`) : modèle en `trust_remote_code`, cache
   monté en lecture seule désormais, `HF_HOME` dédié et `--pids-limit`.
6. **Le filtre réseau du crawler sortait en 0 quand son réseau n'existait pas**
   (`systemd/dgx-web-restrict.service`) : installation neuve = unité « active » sans
   aucune règle. Il échoue maintenant (`Restart=on-failure`), et la migration d'un
   déploiement existant se contente de relancer l'unité.

Corrections préventives issues des hypothèses vérifiables sans déploiement : borne sur
le texte des `questions` du modèle de décision, échec honnête du sidecar image quand
le pipeline n'atteint pas le GPU, sémaphore sur le décodage ASR, règle ebtables de l'OCR
portée par le pont (plus par l'IP du portail), `valid_name` sur les clés S3 de la
migration, répertoire de validation en 1777 (sticky), seau de débit global sur les
routes média `/v1`, et entrées de `workflow_dispatch` passées par `env` au lieu d'être
interpolées dans le shell du runner auto-hébergé.

Un constat a été **rejeté** en vérification : `App::launch` valide l'identifiant,
l'engine, le binaire et les arguments **avant** d'arrêter le modèle courant ; seul le
refus pour mémoire insuffisante suit l'arrêt, et cet ordre est volontaire.
## 2026-11-26 (nuit) — Kodus : le thinking ne s'active que par le NOM du modèle

Retour de l'opérateur : « le mode thinking sur LiteLLM pour le modèle Qwen ne marche
pas ». La cause n'est pas de notre côté. **Kodus ne sonde jamais l'endpoint** : il
déduit les capacités du **nom** du modèle
(`libs/llm/providers/kernel/model-family.ts` : `claude`, `gemini`, `glm`,
`kimi|moonshot|^k<digit>`, `deepseek`, `minimax`, `gpt…|o1-3`, sinon `unknown`).
Leur propre commentaire nomme les exclus : *« llama, mimo and qwen already returned
undefined and still do »* → `thinksByDefault: false` → sélecteur grisé, message
« This model doesn't support reasoning », **quelle que soit** la richesse de notre
`/model/info`.

Deux corrections :

1. **`gpt-5-dgx`, alias de compatibilité** (même moteur, même clé) dont l'identifiant
   tombe dans la famille `openai` de Kodus : son sélecteur propose Off / Medium / High et
   envoie `reasoning_effort`, vocabulaire que le moteur accepte.
2. **Un second mécanisme, mesuré celui-là** : LiteLLM ne transmet un `reasoning_effort`
   que si le `model_info` annonce **exactement** les niveaux du moteur
   (`reasoning_effort_levels`, lus dans `/props → chat_template_caps`). Avec une liste
   plus large (`…high`), le template refuse : 400
   `reasoning_effort "high" is not supported by the chat template`. Une fois les niveaux
   réels annoncés, tout passe.

| effort envoyé | raisonnement produit |
|---|---:|
| `none` | **0 caractère** (vraiment coupé) |
| `low` | 107 caractères |
| `medium` | 140 caractères |
| `high` | 98 caractères (ramené au niveau supporté) |

Fait notable : le hook `dgx_thinking.effort` (`async_pre_call_hook`) **n'est jamais
appelé** par LiteLLM 1.109 — même piège que les hooks asynchrones déjà documentés pour
`cronos_inflight`. Toute traduction de vocabulaire doit donc vivre dans ce que LiteLLM
lit réellement : `model_info`.

Le correctif propre reste en amont : ajouter une famille `qwen` dans Kodus.
## 2026-11-26 — le mode thinking est réparé côté LiteLLM (capacités lues, pas devinées)

Rapport de l'opérateur : « le mode thinking sur LiteLLM pour le modèle Qwen ne marche
pas ». Mesuré, trois défauts distincts :

1. **Le raisonnement n'était annoncé nulle part.** `supports_reasoning` valait `null`
   dans `/model/info`, et une application qui le lit (Kodus, OpenWebUI) en conclut que
   le modèle ne sait pas réfléchir et grise tout son sélecteur.
2. **J'annonçais sept niveaux d'effort** (`none…max`) alors que le template de Qwen3.8
   n'en accepte que **trois** : `low`, `medium`, `xhigh`. Un client envoyant `high`
   recevait `reasoning_effort "high" is not supported by the chat template`. Ces trois
   niveaux, le moteur les déclare lui-même dans `/props`
   (`chat_template_caps.reasoning_effort_levels`) — c'est désormais **là** que
   l'enregistrement les lit, plus dans une liste écrite à la main.
3. **Le portail ne réessayait que sur 500.** llama.cpp répond **400** quand le template
   refuse l'effort : le repli « une fois sans l'effort » ne se déclenchait jamais. Il
   couvre maintenant 400, 422 et 500.

`litellm_models::engine_caps()` lit désormais `/props` **une fois** par enregistrement et
en tire la vision ET les niveaux de raisonnement ; une seule source de vérité, celle du
moteur réellement chargé.

Vérifié à travers LiteLLM après ré-enregistrement : `xhigh` → **166 caractères** de
raisonnement, `low` → **135**, `high` → **172** ; `/model/info` annonce
`supports_reasoning: true` et `reasoning_effort_levels: ["low","medium","xhigh"]`.
## 2026-11-26 — le modèle de décision passe à LiquidAI d1-3B, Clef supprimé

`Cloudflare Clef` (18 Go de GGUF, servi par un second `llama-server` lancé à la demande)
est **retiré** : poids, entrée de catalogue, route LiteLLM. Il est remplacé par
**`LiquidAI/d1-3B`**, un modèle de décision de 3,12 milliards de paramètres construit sur
LFM2.5-VL (multimodal, 32k de contexte) qui rend ses réponses **en une seule passe,
sans générer de tokens** — c'est la définition d'un modèle de décision, et c'est ce que
le contrat System One du portail attend.

**Aucun changement de contrat pour les clients** : le service parle `POST /v1/systemone`
avec le même corps (`state` + `questions` typées `noul`/`choice`/`score`) et la même
réponse (`noul` ; `choice` + `confidence` + `probabilities` ; `score` + `legend`, plus
`usage`). Vérifié à travers LiteLLM sur deux cas réels : « facturé deux fois » →
équipe `facturation` à **96,5 %**, urgence 2,33/3 ; « livraison en retard de 10 jours,
demande un geste » → équipe `livraison` à **95,3 %**.

**Ce qui change dans l'infrastructure** : d1 tourne en **service systemd**
(`d1-decisions.service`, conteneur `d1-decisions:3b-cu130`, publié sur
`172.19.0.1:8002` seulement), et non plus comme un processus lancé par vllm-runner à la
demande. Une décision coûte 8 à 30 ms sur GPU ; garder le modèle chaud (~3 Go) évite de
payer un chargement de 30 s à la première décision. Le `llama-server` de décision et son
`--mmproj` disparaissent avec Clef.

Reste à faire à la main (fichier `.env`, protégé par hook) : poser
`DECISIONS_MODEL=d1-3b` et vider `DECISIONS_ARGS` / le chemin du GGUF de Clef, pour que
la page Admin ne montre plus l'ancien modèle.
## 2026-11-25 (nuit) — « trois mots, puis trois secondes de silence » : l'arbitrage mesuré

Le symptôme rapporté venait de mon propre découpage : une **première proposition très
courte** suivie d'une **longue**. Le tampon de lecture se vide exactement de la
différence, et le silence dure le temps de générer le morceau suivant.

Mesuré de bout en bout (simulation du tampon : audio reçu − temps écoulé) :

| découpage | premier son | pire silence |
|---|---:|---:|
| 16 car. puis 36 (« trois mots ») | 1,4 s | **2,1 s** |
| uniforme 28 car. | 1,8–2,2 s | 1,3–2,0 s |
| **uniforme 36 car.** | 2,4–3,1 s | 0–1,6 s |

**Il n'y a pas de réglage qui donne les deux.** Le modèle produit ~1 s d'audio par
seconde de calcul (RTF ≈ 1) : la génération avance à la vitesse de la lecture, donc le
tampon ne grandit jamais. Des morceaux courts démarrent plus tôt mais paient un coût
fixe par morceau qui rend la génération **plus lente** que la lecture (le tampon se vide) ;
des morceaux longs tiennent le rythme mais retardent le premier son.

Retenu : **morceaux uniformes de 36 caractères** + **rognage du silence** en tête et en
queue de chaque morceau (le modèle en ajoutait à chaque frontière : 12,4 s d'audio
généré pour 9,1 s utiles, ramené à 8,4–9,9 s).

Les deux seules sorties propres :
1. **pré-tampon** dans le lecteur (démarrer après ~2 morceaux) → zéro silence, premier
   son vers 4 s ;
2. **un moteur plus rapide que la parole** (Chatterbox 0,5B est déjà sur la machine).
## 2026-11-25 (nuit, suite) — pourquoi la voix « reste lente », mesuré hop par hop

Mesure de bout en bout (navigateur → Traefik → portail → moteur), qui tranche :

| hop | temps |
|---|---:|
| `/api/csrf` (chaîne + portail, sans moteur) | **47 ms** |
| `/api/voice/speak`, phrase courte | 1,9–2,3 s |
| le même appel, moteur seul | 0,74–0,96 s pour 0,96 s d'audio |

**La chaîne n'ajoute rien** : le portail streame (`Body::from_stream`), Traefik ne bufferise
pas. Le temps est **la génération elle-même** : le modèle produit environ **1 seconde
d'audio par seconde de calcul** (RTF 0,86–1,29 selon la longueur et le froid). Il ne peut
donc jamais prendre d'avance sur le texte — c'est la définition d'un RTF ≈ 1.

Trois pistes vérifiées, aucune n'ouvre de raccourci :
- **streaming audio natif** : il n'existe pas dans l'API. `non_streaming_mode=False` ne
  simule que l'entrée TEXTE (lu dans le paquet) ;
- **vLLM** : 0.34 **ne connaît pas** Qwen3-TTS (aucun module `qwen3_tts`), donc pas de
  streaming par ce chemin ;
- **`torch.compile`** : toujours en compilation après **17 minutes** sur sm_121 — même
  comportement que S2. Abandonné.

**Ce qui a donc été corrigé** : la granularité. La phrase est découpée à chaque
ponctuation, et la **première** proposition est volontairement courte (35 caractères,
≈ 2 s de parole) pour démarrer au plus vite, les suivantes restant longues pour la
prosodie.

| | avant | **après** |
|---|---:|---:|
| premier son, phrase courte | 2 125 ms | **1 085–1 256 ms** |
| premier son, phrase longue | 2 525 ms | **2 282 ms** |

La voix reste **en retard d'environ une proposition** sur le texte, et le temps total
d'une réponse reste voisin de sa durée audio. Pour aller plus vite il faut un moteur plus
rapide que la parole : les candidats déjà présents sur la machine sont Chatterbox (0,5B)
et Kyutai (temps réel, sans voix personnalisée).
## 2026-11-25 (nuit) — la voix arrive plus vite que le texte

Rapport de l'opérateur : « quand le texte est écrit, ça prend du temps à dire ce qui est
écrit ». La cause était mesurable : `/api/speak` attendait la génération de **toute la
phrase** avant d'envoyer le premier octet.

**Corrigé dans le moteur** (`voice-qwen/server.py`)
1. Une phrase longue est coupée à sa première virgule et **chaque proposition est
   envoyée dès qu'elle est prête** (`StreamingResponse`) : le premier son arrive après
   la première proposition, plus après la phrase entière.
2. **Warm-up au chargement** : la première génération d'un processus payait
   l'initialisation CUDA (`Warm-up done in 1.8 s`) ; elle est désormais payée au
   démarrage, pas à la première phrase d'une conversation.

**Mesuré** (premier octet, dans le conteneur) :

| cas | avant | après |
|---|---:|---:|
| phrase courte (0,9 s d'audio) | ~1,1 s | **0,74 s** |
| phrase longue (9,1 s d'audio) | **~9-10 s** | **3,0 s** |

**Débit** : RTF 0,86 sur une phrase longue découpée, 0,96 sur une phrase moyenne à
chaud, 1,29 à froid — la voix tient donc à peu près le rythme de la parole. Elle reste
**en retard d'environ une phrase** sur le texte, ce qui est inhérent à un TTS qui ne
streame pas l'audio : `generate_custom_voice` rend toujours la phrase complète
(`non_streaming_mode=False` ne simule que l'entrée texte, vérifié dans le paquet).

`torch.compile` testé : compilation toujours en cours après 8 minutes sur sm_121 — on
reste en eager. Pour supprimer complètement le retard, la suite est de servir
Qwen3-TTS **via vLLM** (le modèle y est supporté avec un vrai streaming audio).
## 2026-11-25 (soir) — S2 supprimé, et ta voix passe au fine-tune Qwen3-TTS 1.7B

Fish Audio S2 Pro est **retiré** (conteneur, image, 11 Go de cache, code et câblage).
Il est remplacé par une **voix fine-tunée** sur `Qwen3-TTS-12Hz-1.7B-Base`, le modèle
que Qwen destine explicitement au fine-tune (« can be used for fine-tuning »).

**Entraînement réel sur la DGX**, recette officielle `QwenLM/Qwen3-TTS/finetuning` :
481 extraits du dataset (25,5 min), rééchantillonnés en 24 kHz (Qwen3-TTS refuse les
autres taux — `Only support 24kHz audio`), codes audio extraits par
`Qwen3-TTS-Tokenizer-12Hz`, puis `sft_12hz.py` (10 époques, batch 32, lr 2e-6,
speaker « alice »). Deux obstacles levés en route : `attn_implementation` forcé sur
`flash_attention_2` (aucune roue pour sm_121) → passé à `sdpa` ; `--init_model_path`
attend un **chemin local**, pas un identifiant Hub.

**Le résultat est vérifié objectivement**, pas à l'oreille : les phrases générées sont
transcrites par Whisper large-v3-turbo et retombent **mot pour mot** —
« Salut, je suis ta voix fine-tunée sur la DGX. », « Le serveur a redémarré cette nuit à
3 heures et la sauvegarde s'est bien passée. »

**Le moteur `voice-qwen` gagne ce qu'il n'avait pas** : `QWEN_TTS_FINETUNE_DIR` +
`QWEN_TTS_SPEAKER` chargent le checkpoint local et parlent avec le nom du locuteur
(aucun extrait de référence à l'inférence), plus les routes `/api/speak` (PCM 24 kHz) et
`/tts` (wav/mp3/pcm). `model-info` annonce `conversation: true` quand ce mode est actif,
ce que le portail lit déjà.

| | S2 Pro (supprimé) | **Qwen3-TTS fine-tuné** |
|---|---|---|
| décodage (RTF) | **3,3** (inutilisable en direct) | **1,18** |
| mémoire | ~17 Go | ~6 Go |
| mode vocal | oui | **oui** (`/api/speak`) |
| voix installée | référence audio | **checkpoint `/var/lib/qwen-tts-finetuned/active`** |

Nouvelle variante admin « Voix fine-tunée (Qwen3-TTS 1.7B, mode vocal) »
(`custom-qwen-tts`), son script `voice-qwen-custom-recreate.sh`, sa règle sudoers.
Le modèle de chat a été arrêté le temps de l'entraînement (la machine est venue à 4 Go
libres) puis relancé : 4 × 256k, 57 Go libres.
## 2026-11-25 — la voix S2 Pro tourne sur la DGX : elle parle, mais trois fois trop lentement

Premier test réel du moteur `voice-custom/` sur le GPU. **Il fonctionne** — et trois
défauts que seul le GPU pouvait révéler sont tombés.

**Blocages corrigés dans l'image**
1. `torch.compile` (Inductor) compile pour sm_121 pendant des dizaines de minutes sans
   émettre un seul échantillon : après 20 min, toujours à `0/1023`. Le moteur passe en
   **eager par défaut** (`S2PRO_COMPILE=1` pour le réactiver) ; `try_voice.sh` suit avec
   `S2PRO_COMPILE=0`.
2. `torchaudio.load` en 2.10 **ne décode plus par lui-même** : il passe par TorchCodec,
   dont la roue ne se charge pas contre cette ABI de torch
   (`libtorchcodec_image.so`). fish-speech ne pouvait donc pas lire la référence.
   L'appel est remplacé par **libsndfile** (chemin et `BytesIO`), patch appliqué au
   build.
3. Conséquence de 2 : le backend « ffmpeg » choisi par fish-speech est le chemin cassé ;
   le patch le contourne entièrement.

**Mesures réelles** (quatre références construites depuis le dataset, mêmes 8 phrases) :

| référence | durée | RTF | 1ʳᵉ phrase |
|---|---:|---:|---:|
| court | 14,1 s | 2,86 | 7,9 s |
| moyen | 17,9 s | 2,97 | 7,1 s |
| long | 26,5 s | 3,08 | 7,8 s |
| varie | 20,2 s | 3,42 | 8,7 s |

Chargement : **96,5 s** en eager (poids dans le cache HF, aucun téléchargement).
Moteur réel lancé sur `voice_net` : `engine: fish-s2-pro`, `conversation: true`,
`loaded: true`, `voices: ["alice"]`, `compiled: false`. Une phrase de 2,93 s d'audio
demande **9,7 s** (RTF **3,31**).

**Verdict** : RTF ≈ 3 signifie que le mode vocal du playground prendrait trois fois la
durée de la phrase pour la dire — inutilisable en conversation. Le moteur reste
excellent pour la synthèse hors conversation (`/tts`, `/v1/audio/speech`). Pour du direct
il faudrait un backend réellement en flux (vLLM-Omni ou SGLang-Omni servent S2 Pro trame
par trame), ou rester sur Kyutai pour le mode vocal.

Échantillons à écouter : `~/voice-runs/s2/samples/<candidate>/01..08.wav`. La voix
installée est `moyen` (`/var/lib/voice-custom/active`). ~17 Go de mémoire unifiée.
## 2026-11-25 (après-midi) — modèle changé : Qwen3.8-Flash-Next, et il voit

Inkling cède la place au modèle qui était au catalogue depuis le 14 :
**`qwen38-flash-next-Abliterated-Uncensored`** (79 Go, IQ3_S en deux éclats, llama.cpp).
C'est le changement que les 42 Go rendus par le passage à 256k permettent.

| | Inkling-2-Mini | **Qwen3.8-Flash-Next** |
|---|---|---|
| sessions | 4 × 256k | **3 × 256k** (1M au total) |
| entrée / sortie annoncées | 192k / 64k | **192k / 64k** |
| décodage mesuré | 30,9 tok/s | **21,8 tok/s** |
| préremplissage | 274 tok/s | **127 tok/s** |
| RAM libre | 62 Go | **29 Go** |
| vision | non (pas de mmproj) | **oui** (`vision: true`, `video: true`) |

**La vision est active pour la première fois** : le lancement passe
`--mmproj mmproj-Qwen3.8-Flash-Next-BF16.gguf`, que le catalogue portait déjà sans
qu'il soit utilisé. Vérifié de bout en bout à travers LiteLLM : une image PNG envoyée
en base64 est décrite correctement (« Un cercle rouge plein sur un fond blanc, comme le
drapeau du Japon. »), et l'API annonce `supports_vision: true`.

Chat → « OK », tool calling → `recherche_web` avec une question météo, 3 × 262 144
chargées, 29 Go libres. Compteur du chien de garde pendant le chargement : **33,9 Go
libres au minimum**, jamais sous le plancher.

Pour revenir à Inkling : Admin → Modèles → « Lancer » sur
`inkling-2-mini-abliterated` (ou `POST /launch` avec ses arguments du catalogue).
## 2026-11-25 — contexte ramené à 256k par session (192k in / 64k out)

Quatre sessions de **262 144** tokens : l'API annonce **196 608 entrées (192k)** et
**65 536 sorties (64k)** par session, via `--n-predict 65536` sur une fenêtre de 256k.

| configuration | RAM libre | vitesse mesurée |
|---|---:|---:|
| 4 × 512k, 192k in… (avant) | 20 Go | ~30 tok/s |
| **4 × 256k, 192k in / 64k out (servi)** | **62 Go** | **30,9 tok/s** |

Le prix en vitesse est nul — la taille du contexte ne change pas le décodage, ce qui
confirme la mesure du 24 (1,5M et 2M donnaient déjà la même chose). Le gain est
ailleurs : **42 Go rendus**, de quoi relancer le sidecar image à côté du modèle et
laisser la validation rejouer ses journeys lourds au lieu de les refuser.

Vérifié après relance : 4 × 262 144 chargées, chat → « OK », tool calling →
`recherche_web` avec une question météo, 62 Go libres.
## 2026-11-25 — voix personnalisée : le mode vocal avec la voix de l'opérateur (S2 Pro)

Nouveau moteur `voice-custom/` : Fish Audio S2 Pro qui clone une voix de référence
(extrait + transcription exacte), servi comme quatrième moteur du conteneur `voice`
(même nom, même réseau, port 8004). Il parle le contrat du mode vocal (`/api/speak`,
PCM en flux, 44,1 kHz) et l'annonce avec `"conversation": true` dans `/api/model-info`.
Le portail ne compare plus le nom du moteur à `kyutai` : `media::conversation_engine`
accepte Kyutai OU tout moteur qui déclare ce drapeau (Chatterbox et Qwen3-TTS restent
dehors, ils répondent 404 sur `/api/speak`). Le clonage depuis la page refuse ce moteur.

**Référence plutôt que fine-tuning** : la doc de fine-tuning de Fish Audio déconseille
de fine-tuner ce checkpoint aligné par RL, et précise que leur LoRA apprend la façon de
parler, pas le timbre. La voix personnelle est donc une référence bien choisie, encodée
une fois et gardée en cache par le moteur.

Chaîne complète dans `voice-custom/README.md` : `reference/try_voice.sh` (quatre
références candidates construites depuis le dataset, mêmes phrases rendues avec chacune,
RTF mesuré), `install-voice.sh` (copie root, bascule atomique du lien
`/var/lib/voice-custom/active`), puis Admin → Modèles → « custom-voice ». Rien ne
redémarre à l'installation.

Image : fish-speech épingle torch 2.8, sans build pour le GB10 (sm_121) ; le code
d'inférence est installé sans ses épingles sur torch 2.10 cu130, avec un jeu de
dépendances dont la chaîne d'import a été vérifiée au commit `0f8a12e`.

Au passage : la page d'accueil affichait « Chatterbox » pour Kyutai ; le libellé suit
maintenant le vrai moteur.

**Non mesuré ici (pas de GPU)** : le chargement réel de S2 Pro sur le GB10, torch.compile
sur sm_121 (repli automatique en eager), et la latence du premier son. `try_voice.sh`
mesure les trois. ~17 Gio de mémoire unifiée une fois chargé.

**Deux défauts d'image corrigés à la vérification du 2026-11-25** : le patch ne se
construisait pas.
1. `librosa==1.0.1` et `ormsgpack==1.13.1` exigent **Python ≥ 3.11**, alors que la base
   `nvidia/cuda:13.0.3-runtime-ubuntu22.04` fournit Python **3.10** : `pip` échouait sur
   `No matching distribution`. Base passée à **Ubuntu 24.04** (Python 3.12, digest
   épinglé), où toute la liste se résout.
2. Ubuntu 24.04 marque son Python « externally managed » (PEP 668) et son `pip` est
   géré par Debian : l'étape `pip install --upgrade pip` échouait sur
   `Cannot uninstall pip 24.0, RECORD file not found`. L'auto-mise à jour est retirée
   (pip 24.0 résout les pins) et `--break-system-packages` ajouté.

Vérifié après correction : l'image **se construit** ; `ModelManager`, `ServeTTSRequest`
et `tts_inference_engine` existent bien à ce commit (`modded_dac_vq` est une config
réelle du dépôt) ; `fishaudio/s2-pro` est public et pèse 8,5 Go de poids + 1,7 Go de
codec ; le serveur HTTP, lancé avec un moteur factice, rend `conversation: true`,
streame du PCM 44,1 kHz, refuse au-delà de 1000 caractères (413), découpe une phrase
longue en deux, et sert WAV/MP3/PCM ; `install-voice.sh` et `voice-custom-recreate.sh`
appliquent leurs gardes et basculent le lien `active` de façon atomique.

## 2026-11-24 — vitesse réelle d'Inkling, et l'incident que j'ai provoqué

Demande : « on est à 20 tok/s, peut-on aller plus vite ». Réponse mesurée, banc
reproductible (`scripts/bench-llamacpp.py`, même prompt, même budget, 3 passes,
`timings.predicted_per_second` du moteur et non l'affichage du portail) :

| configuration | décodage | préremplissage | RAM libre |
|---|---:|---:|---:|
| **4 × 512k, q4, fa on (servi)** | **29,7 / 29,4 / 29,8 / 33,3 tok/s** | 252–274 tok/s | 18–24 Go |

Les 19,4 tok/s du 23 étaient une mesure du PORTAIL (elle inclut son propre
chronométrage sur une réponse longue), pas le moteur. La vitesse ne dépend pas de la
taille du contexte : 1,5M donnait 29,3, 2M donne 29,7–33,3 — l'écart entre passes est
de ±10 %, donc toute comparaison sous 10 % est du bruit.

**Ce que la doc officielle propose, et pourquoi rien ne s'applique ici** :
`docs/speculative.md` (le seul levier vraiment gros) exige un modèle brouillon ou un
checkpoint EAGLE-3 entraîné pour la cible — il n'en existe pas pour `inkling2_loop`.
`docs/moe-cache.md` ne sert que si les experts restent en RAM hôte (`-cmoe`/`-ncmoe`) ;
ici tout est sur le GPU. `--flash-attn on` et le cache q4 sont déjà en place.

**L'incident (16:19)** : j'ai testé `--batch-size 4096 --ubatch-size 2048` sur le pool
de 2M tokens. En deux minutes `MemAvailable` est tombé à zéro, OOM global, `netbird`
tué, le bureau avec, et le pilote a répondu `NV_ERR_NO_MEMORY`. La ligne qui explique
tout est en tête du log : `common_fit_params: failed to fit params to free device
memory: n_gpu_layers already set by user to 999, abort` — puis il a alloué quand même.
Le plancher mémoire du runner ne pouvait pas l'attraper : il est vérifié AVANT le
lancement (la machine était vide), c'est le buffer de calcul du lancement lui-même qui
a grossi.

**Ce qui protège maintenant** : `scripts/bench-llamacpp.py` a un chien de garde qui tue
`llama-server` sous 12 Go libres, attend **≥ 100 Go disponibles** avant chaque
lancement (le pilote rend la mémoire du modèle précédent avec un retard : trois
lancements de suite sont morts sur `failed to fit params` alors que `MemAvailable`
affichait 110 Go), et **plafonne l'ubatch à 1024**. Le service a été relancé sur la
configuration connue bonne : 4 × 524 288, chat vérifié.

## 2026-11-24 (soir) — le raisonnement est choisi par l'app, plus par le serveur

Le lancement d'Inkling portait `--chat-template-kwargs {"reasoning_effort":"low"}` :
un niveau **imposé par le serveur**. Retiré — le template reprend son défaut, et
c'est la requête qui décide.

**Ce qui change, mesuré sur le moteur** (même question, même budget) :

| réglage de la requête | taille du raisonnement |
|---|---:|
| aucun (défaut du template) | 165 car. |
| `reasoning_effort: low` | 135 car. |
| `medium` / `high` | plus long |

**Ce que le portail envoie** : `enable_thinking` selon le sélecteur (Auto /
Toujours / Jamais) et `reasoning_effort` quand l'utilisateur en choisit un.
Nouveau : « Jamais » ajoute `reasoning_effort: "low"`, parce qu'Inkling **ne sait pas
ne pas réfléchir** — `none` est ignoré (168 car.) et `enable_thinking: false` aussi.
« Jamais » signifie donc « le minimum que ce modèle sait faire », pas « rien ».

**LiteLLM ne fixe plus rien non plus** : `register` n'ajoute
`chat_template_kwargs` que si le lancement en porte, et la clé est alors **absente**
(pas `null`) sinon. Un client API qui ne demande rien obtient le défaut du template ;
s'il demande, il obtient sa valeur — vérifié : 165 car. sans réglage, 135 avec `low`.

## 2026-11-24 (suite) — le partage 128k in / 384k out

Le contexte par session est de 512 k, et l'entrée annoncée est maintenant
**131 072 tokens** (128 k) comme demandé : la réserve de sortie passe à 393 216
(`--n-predict 393216`), d'où l'affichage « Input context 128k / Output context
384k » dans l'interface et dans `/model/info`.

Catalogue et LiteLLM à jour, vérifié après relance : chat → « OK », tool calling →
`recherche_web` avec une question météo, 4 × 524 288 toujours chargées, 21 Go libres.

L'ancien réglage (n-predict 65536) annonçait 458 752 in / 65 536 out : c'était le
partage par défaut, pas la demande.

## 2026-11-24 — « utilise internet » n'armait rien : le déclencheur était trop étroit

Rapport de l'opérateur : « plusieurs fois j'ai lancé le playground pour lui demander
de regarder sur internet une info, et il n'arrive jamais à les utiliser ». Revue
complète du chemin des outils — la panne était **une seule**, mais elle suffisait.

**Ce qui marchait** : les outils sont bien offerts au modèle (`websearch::tools`),
Inkling **appelle** `recherche_web` avec une bonne requête quand on les lui donne
(vérifié : `finish_reason: tool_calls`, `{"question":"météo Nantes demain"}`), la
prélecture déterministe injecte les résultats, et l'interface envoie bien
`web: true` par défaut.

**Ce qui cassait** : la phrase de l'opérateur — « utilise internet pour regarder »
— ne matchait **aucune** des quatre portes qui arment la recherche
(préférence utilisateur, drapeau client, **déclencheur**, service). Le déclencheur
connaissait « cherche sur internet », « fais une recherche », « des infos sur »,
mais pas « utilise internet », « via le web », « va sur internet », « tu peux
regarder sur internet ». Sans déclenchement : pas d'outil, et le modèle répond
honnêtement qu'il n'a pas accès au web.

**Corrigé** : deux familles de formulations ajoutées (`utilise/utiliser/via/avec/
par/passe par/va(s) sur … internet|le web|le net`, et `peux/tu peux/veux + chercher|
regarder|aller|voir`). Une **table de 18 phrases positives et 8 négatives** verrouille
le comportement, avec la phrase de l'opérateur en dur.

**Vérifié en vrai** dans l'interface, avec la phrase exacte : l'étape
`searxng · searching for “utilise internet pour regarder la météo à Nantes demain”`
apparaît, et la réponse cite les adresses réelles (eociel, Météo-France, allosurf).

## 2026-11-24 — Inkling à 512 k par session (2 M au total)

Quatre sessions de **524 288 tokens**, cache **q4_0**, `--n-predict 65536` :
l'API annonce **458 752 entrées / 65 536 sorties** par session (30k de plus que
demandé en entrée). Catalogue et LiteLLM à jour.

Prix mesuré, à comparer au réglage précédent :

| configuration | RAM libre | vitesse |
|---|---:|---:|
| 4 × 393 216, q4 (avant) | 35 Go | 29,3 tok/s |
| **4 × 524 288, q4 (servi)** | **19 Go** | **19,4 tok/s** |

Deux conséquences, mesurées et non supposées :
- **le sidecar image ne peut plus démarrer** à côté du modèle (~19 Go libres) :
  c'est le journey « image » qui a été refusé par la garde mémoire de la
  validation, pas un échec ;
- la **recherche web fonctionne** quand même à cette marge (journey vert, 4 étapes).

Validation : **114 contrôles verts, 0 échec**, 2 journeys lourds **refusés pour
mémoire** (web search, image) — la garde `VALIDATE_HEAVY_MEM_MIN_GIB` fait
exactement son travail. Après vérification, la recherche web a été rejouée seule
et passe ; l'image ne peut pas, par construction, à 19 Go.

Rappel du compromis : 384k/session donnait 29,3 tok/s et 35 Go libres ;
512k/session donne 19,4 tok/s et 19 Go. Le cran au-dessus (4 × 640k) n'est pas
raisonnable. Trois sessions de 512k laisseraient 27 Go et la marge pour l'image —
à choisir si le sidecar image compte plus que la quatrième session.

## 2026-11-23 (nuit) — Inkling : 4 × 384 k de contexte, cache q4 mesuré

Le contexte d'Inkling passe de 131 072 à **393 216 tokens par session** (4 sessions,
1,5 M au total), et **le cache KV est en q4_0** — sur ce modèle le compromis est
excellent, contrairement à Flash-Next.

| configuration | RAM libre | vitesse |
|---|---:|---:|
| 4 × 262 144, cache f16 | 31 Go | 30,4 tok/s |
| 4 × 262 144, cache **q4_0** | **53 Go** | 29,1 tok/s (−4 %) |
| **4 × 393 216, cache q4_0** (retenu) | **35 Go** | **29,3 tok/s** |

Sur Flash-Next, le q4_0 avait fait tomber le débit à 0,2 tok/s ; ici il coûte 4 %
pour 22 Go rendus — d'où le passage à 1,5 M au total. Au-delà (4 × 524 288), il ne
resterait qu'une quinzaine de Go : refusé, c'est ce manque de marge qui a tué le
bureau le 23 au soir.

Limites annoncées par l'API : **327 680 entrées / 65 536 sorties** par session.
Vérifié après chargement : 29,3 tok/s, tool calling (`{"city":"Nice"}`,
`finish_reason: tool_calls`), 35 Go libres.

## 2026-11-23 (nuit) — un modèle ajouté doit marcher au chat ET à l'API

Trois défauts trouvés en ajoutant Inkling, tous corrigés.

**Le modèle servi n'était pas enregistré dans LiteLLM.** Le portail enregistre
(`litellm_models::register`) après un lancement réussi — mais un lancement fait
directement sur le runner le contourne, et le chat répond alors 400 « Invalid
model name » alors que le moteur sert. `follow_launch` vérifie maintenant, une
fois le modèle **en service**, que LiteLLM le connaît et l'enregistre sinon
(`ensure_served`), puis repointe `auto-model`.

**Les réglages de template étaient perdus à l'API.** LiteLLM envoyait toujours
`enable_thinking: false` — sans effet sur un template qui attend
`reasoning_effort`, d'où des réponses vides pour tout client avec un petit
`max_tokens`. `register` dérive désormais les `chat_template_kwargs` des
`--chat-template-kwargs` du lancement : l'API et le playground envoient la même
chose au même modèle.

**Le test API réclamait 16 tokens à un modèle qui réfléchit.** Le budget est
passé à 200, avec la raison écrite dans le test.

Vérifié en vrai : chat sur `inkling-2-mini-abliterated` → « OK » ; tool calling →
`finish_reason: tool_calls`, `{"city":"Lyon"}` ; `auto-model` repoEinté sur lui ;
journey « API keys » vert (200 + réponse) ; validation **121/0**.

## 2026-11-23 (soir) — Inkling-2-Mini, llama.cpp master, vLLM 0.34, et le plancher mémoire

**Pourquoi le bureau a disparu à 18:19.** Un lancement à 4 sessions × 1 M tokens a
demandé au noyau plus de mémoire que la machine n'en a : `global_oom`, et l'OOM killer
— aveugle à la mémoire GPU — a tué `gnome-shell` et `nxnode.bin` (RSS 10 Mo) au lieu du
coupable. La machine n'a pas redémarré (uptime 6 jours) : c'est **la session qui est
morte**. Deux garde-fous n'ont pas joué :
- **le plancher mémoire du runner** (`MIN_FREE_TO_LAUNCH_GIB = 30`) n'était câblé que
  sur le watchdog, **pas sur `/launch`** : le lancement est passé avec 28 Go libres ;
- **earlyoom** ne peut rien viser d'utile : la mémoire GPU n'apparaît dans aucun RSS.

**Corrigé : le plancher s'applique maintenant à `/launch`** (il arrête d'abord le modèle
précédent, attend la libération, puis refuse en 409 sous le seuil). Un lancement à
28 Go libres est désormais **refusé**, pas subi.

**Mesures du cache KV d'Inkling** (faites, pas estimées) : ~60-130 Kio par token.
Conséquence : 4 sessions × 512 k = 2 M tokens ≈ 130-260 Go → **impossible**.
Configuration retenue : `--ctx-size 524288 --parallel 4 --n-predict 65536` = **512 k
au total, 131 072 par session**, cache **f16** (le q4_0 n'économise que 17 % et a coûté
0,2 tok/s sur Flash-Next). Mesuré après chargement : **58 Go libres**.

**Inkling-2-Mini-abliterated** remplace `edge0-145b` au catalogue (poids Edge0 : 106 Go
supprimés, plus le moteur strata de 1,1 Go). Chargé avec `--jinja` (activé par défaut
dans master) et `--chat-template-kwargs {"reasoning_effort":"low"}` comme le demande la
fiche. Vérifié : chat (`OK`), **tool calling** (`finish_reason: tool_calls`, arguments
`{"city":"Paris"}`), raisonnement dans `reasoning_content`. **Pas de vision** : la fiche
dit explicitement que le tour de vision n'est pas converti — aucun `mmproj` dans le
dépôt, donc rien à activer.

**Moteurs mis à jour** : llama.cpp **master 87f816e** (CUDA 13, sm_121) est le binaire
par défaut (`LLAMA_BIN`), l'ancien reste joignable par `--llama-v100` ; il est le seul à
connaître `inkling2_loop`. vLLM **0.34.0** est installé dans `/root/venvs/vllm-034` et
s'active par `--vllm-034` (0.32 reste le défaut), vérifié : `torch 2.14.0+cu130`,
`cuda: True`.

## 2026-11-23 (suite) — les cinq points ouverts du run 2 sont fermés

**Deux secrets, plus un seul.** `MEDIA_TOKEN` est désormais distinct de
`RUNNER_TOKEN` : le conteneur LiteLLM, qui est la porte publique, ne détient plus
l'autorité de lancement du runner. Mesuré : `x-media-token: MEDIA_TOKEN` →
**502** (le sidecar image est arrêté, donc la requête a été acceptée), l'ancien
`RUNNER_TOKEN` → **401**. Les modèles média ont été ré-enregistrés avec le nouveau
jeton (`scripts/register-media-models.sh` lit `MEDIA_TOKEN`).

**`/metrics` a son jeton.** `METRICS_TOKEN` est défini dans `.env` ; sans lui
l'endpoint répond 403 avec un message explicite. Mesuré : **200** avec le jeton,
**403** sans. Aucun Prometheus n'est installé sur cette machine : si le scrape
existe ailleurs, il lui faut `authorization: { credentials: <jeton> }`.

**Le `redirect_uri` OAuth n'est plus choisi par l'appelant.** Il est construit
depuis `DGX_WEB` (l'adresse publique configurée) ; les en-têtes ne servent plus
que de dernier recours pour une installation non configurée. Même correction
pour Discord, qui recalculait en plus l'URI au retour. Test unitaire ajouté.

**Le contrôle d'URL finale de la recherche web est obligatoire.** Le crawler
épinglé renvoie `redirected_url` même sans redirection (mesuré sur deux pages) :
une page sans adresse finale vérifiable est maintenant refusée, au lieu d'être
acceptée par absence.

**`local:` ne remonte plus.** `launch_plan` confinait un slug `local:../../` à
rien : la fonction `local_slug` refuse tout segment `..` et tout chemin absolu.

Et deux unités laissées « différées » par le run 2 sont maintenant **couvertes** :
le jeton OIDC (signature, alg borné, aud/exp/nonce, état lié à la session) et
WebAuthn (origin, rpIdHash, challenge, compteur, compte tiré du défi) — les deux
sont propres.

## 2026-11-23 — correctifs de l'audit de sécurité

Quatre constats de l'audit `portal-rs/src` (run `dgx-2026-11-23-r1`) sont corrigés.

**1. Cache SSO : une rétrogradation n'est plus annulée.** Une entrée périmée ne
sert plus de rôle : `resolve_sso_identity` interroge l'annuaire **maintenant** et
**refuse la connexion** si la résolution échoue, au lieu de servir le tuple
d'avant la rétrogradation. Un échec de rafraîchissement ne laisse donc plus un
admin périmé vivre indéfiniment. En plus, `sso_cache_forget` vide ce que le
cache croit d'un compte dès qu'une synchronisation de groupes le changeait —
sans quoi la connexion suivante réimportait l'ancien `memberOf`.

**2. Un nom géré par le portail n'a plus de seconde porte.** Un échec du mot de
passe **local** rebondissait sur un bind annuaire avec le même identifiant : une
entrée annuaire homonyme ouvrait le compte local et héritait de son rôle. La
règle est désormais explicite (`credential_source`) et testée : ligne locale =
source autoritaire ; l'annuaire ne sert que les noms que la plateforme ne gère pas.

**3. `/metrics` n'est plus lisible depuis un conteneur.** Le garde testait la
**présence** de `cf-connecting-ip`, donc un conteneur qui l'omettait lisait la
télémétrie hôte. Il vérifie maintenant le **pair** : boucle locale ou passerelle
réseau du conteneur (l'hôte, qui arrive masqué par le port publié), ou une
adresse listée dans `METRICS_PEERS`. Mesuré après déploiement : hôte **200**,
crawl4ai **403**, hôte avec en-tête Cloudflare **403**.

**4. La garde d'URL de la recherche web échoue fermée.** Un nom non résolu était
traité comme public (`unwrap_or(false)`) ; il est désormais refusé. La portée
résiduelle du rebinding DNS est mesurée et documentée (services internes
**publics** seulement — la télémétrie ne fuit plus).

**5. Durcissement latent.** La liste blanche du média-gateway acceptait un
préfixe : `view%2f..%2f..%2fapi%2fqueue` passait et devenait `/api/queue`.
Liste stricte (pas de `..`, de barre inversée, de `?`, de `#`), un seul segment
après `history/`.

Tests : 192 tests unitaires verts, dont quatre nouveaux qui pincent ces règles.

## 2026-11-17 (suite 4) — le moteur de décision aussi a son catalogue

Le modèle de décision (System One, `/v1/systemone`) était choisi par
**`DECISIONS_MODEL` dans l'environnement** : en changer imposait d'éditer `.env`
et de **redémarrer le runner — ce qui tue le modèle de chat**. Il a maintenant
`decisions_configs`, comme les autres : un onglet « Décisions » dans le
catalogue, un bouton « Ajouter un modèle de décision », une recherche Hugging
Face, une suppression par ligne.

La ligne choisie **voyage avec la demande de démarrage** : le portail envoie
`{model, name, args}` à `/decisions/start`, le runner construit une configuration
pour CETTE exécution (`start_with`) sans toucher à la sienne. Validé en vrai :
démarrage depuis le catalogue → `{"model":"clef-q4km","ok":true,"port":8002,
"status":"starting"}`, puis `/v1/models` sur 8002 annonce `clef-q4km`, et le
moteur s'arrête proprement (`{"ok":true,"status":"stopped"}`, 27 Go rendus).

Le moteur reste **arrêté** par défaut (il coûte ~17 Go à côté du modèle de chat) ;
c'est un clic, et il est désormais réversible sans arrêter le chat.

## 2026-11-17 (suite 3) — image et vidéo deviennent modulaires

Comme l'OCR et les LLM : un catalogue, un bouton « Ajouter », une recherche
Hugging Face filtrée sur la catégorie, et un lancement qui lit la ligne choisie.

**Image** (`image_configs`) : chaque entrée porte le dépôt diffusers, le dossier
local, le nom affiché et **les deux réglages d'inférence qui dépendent du
modèle** — un modèle distillé tourne à 4 étapes / guidance 1.0, un modèle complet
demande 28 à 50 étapes / guidance 4 à 6. Ces valeurs étaient écrites en dur dans
`image-recreate.sh` pour FLUX seul ; le script valide désormais ses arguments
**par forme** (slug, bornes), plus contre une liste fermée, et le runner les
transmet. Le lancement ne compare plus à une constante.

**Vidéo** (`video_configs`) : les gabarits ComfyUI portaient les noms de fichiers
(`unet_name` au nœud 127, les deux VAE aux nœuds 119 et 120), donc un seul modèle
pouvait tourner. Le graphe substitue maintenant les fichiers de l'entrée
catalogue ; les noms sont validés (pas de `/`, pas de `..` — ComfyUI les résout
dans ses propres dossiers).

Les deux catalogues sont amorcés (FLUX.2 Klein 4B, MiniMax H3) pour qu'ils ne
soient jamais vides, et les poids se déposent côté hôte : le catalogue **nomme**
les fichiers, il ne les télécharge pas.

Bug attrapé au passage : mes requêtes `CREATE TABLE` d'`image_catalog.rs`
contenaient un `\\` (échappement) au lieu d'une continuation de ligne — la table
n'était jamais créée et le catalogue restait vide, sans erreur visible. Corrigé,
et vérifié : les deux listes remontent dans `/api/admin`.

## 2026-11-17 (suite 2) — voix : un vrai « Ajouter un modèle », image/vidéo expliqués

**Voix** : le catalogue a maintenant son bouton et son dialogue. La liste est
**recherchable** mais bornée aux **6 moteurs que le sidecar sait construire**
(kyutai, Qwen3-TTS 1.7B/0.6B, chatterbox, turbo, multilingual) — c'est la liste
fermée que le backend valide (`VOICE_REPO_IDS`). Sélectionner pré-remplit le nom
(`tts-1.6b-en-fr` par exemple) ; « Ajouter » écrit dans `voice_configs`.

**Image, vidéo, décisions** : pas de catalogue, et c'est désormais **écrit dans
l'écran** plutôt que silencieux —

| catégorie | pourquoi il n'y a rien à ajouter |
|---|---|
| Image | le sidecar sert un modèle fixe, `black-forest-labs/FLUX.2-klein-4B`, codé en dur dans le lancement |
| Vidéo | le pipeline est un **workflow ComfyUI figé** (MiniMax-H3) : aucun identifiant de modèle n'est exposé |
| Décisions | un seul modèle, `clef-q4km` |

Un bouton « Ajouter » dans ces trois-là aurait promis des modèles que rien ne
peut servir : mieux vaut une phrase qui le dit.

## 2026-11-17 (suite) — la recherche Hugging Face dans les autres catégories

Deux corrections demandées :

**La liste disparaît après « Utiliser ».** Elle restait affichée sous un
formulaire pré-rempli, sans qu'on sache plus quel modèle les champs décrivaient.

**« Ajouter un modèle » suit la catégorie.** Le bouton du catalogue est maintenant
générique : il annonce sa catégorie (« Ajouter un modèle OCR »), cherche la tâche
Hugging Face correspondante (`text-generation` pour les LLM, `image-to-text` pour
l'OCR) et écrit dans le bon catalogue (`model_configs` ou `ocr_configs`). Vérifié
dans l'interface : onglet OCR → dialogue → « nougat » → results filtrés.

**Ce qui n'a pas pu être fait, et pourquoi** (vérifié dans le code, pas supposé) :

| catégorie | catalogue | recherche HF |
|---|---|---|
| LLM | `model_configs` | ✅ |
| OCR | `ocr_configs` | ✅ |
| Voix | liste **fermée** de 6 moteurs (`VOICE_REPO_IDS`) | ❌ un dépôt arbitraire ne serait pas servi par le sidecar |
| Image / Vidéo | **aucun catalogue** : ce sont des checkpoints ComfyUI | ❌ il faudrait un téléchargeur vers `ComfyUI/models/…` par sous-dossier |
| Décisions | modèle fixe (`clef-q4km`) | ❌ aucun catalogue |

## 2026-11-17 — chercher, préremplir et télécharger un modèle depuis l'admin

Dans Admin → Modèles → « Ajouter un modèle », le formulaire s'ouvre désormais sur
une **recherche Hugging Face en direct** : tout le catalogue du site, filtré sur
la tâche de la catégorie éditée (`text-generation` pour les LLM), jamais une liste
statique. Sélectionner un résultat **pré-remplit** le nom, le moteur et les
arguments du moteur, et affiche ce que coûtera le téléchargement.

D'où viennent ces valeurs, parce que c'est tout l'intérêt :

| champ | source |
|---|---|
| moteur | présence d'un `.gguf` → **llama.cpp**, sinon **vLLM** |
| contexte | **en-tête GGUF** (`<arch>.context_length`, lu par une requête HTTP `Range` de 512 Kio) ou `config.json` → `max_position_embeddings` |
| arguments | `--ctx-size <ctx> --parallel 4 --n-predict <ctx/4> --n-gpu-layers 999 --flash-attn on --jinja` en llama.cpp, `--max-model-len <ctx>` en vLLM |
| taille | somme des fichiers du dépôt |
| accès | le champ `gated` du dépôt, affiché tel quel |

Vérifié sur de vrais dépôts : `Qwen/Qwen3-8B-GGUF` → llama.cpp, **contexte 40 960**
lu dans le GGUF, 32 Go ; `google/gemma-3-27b-it` → vLLM, 32 768 (config.json),
54,9 Go, accès sur autorisation.

**Et l'ajout télécharge** : la ligne de catalogue seule ne sert à rien, un
lancement répondrait « not in HF cache ». Le dialogue enchaîne donc
`/admin/model/add` puis `/admin/model/download`. Mesuré de bout en bout sur
`ggml-org/gemma-3-270m-GGUF` : **291 Mo en 54 s**, puis nettoyé.

Un vrai bug trouvé au passage : ce premier téléchargement a échoué avec
`PermissionError … /root/.cache/huggingface/token`. `HF_HOME` pointe sur le cache
de l'opérateur, mais le runner tourne en `vllmrunner` et le jeton était en
`0600 root:root`. Il est passé en **`0640 root:vllmrunner`** — lisible par le seul
compte qui en a besoin.

## 2026-11-16 (suite 6) — le 500 « System message must be at the beginning »

Erreur vue côté client : `litellm.InternalServerError … While executing
CallExpression at line 3211 … raise_exception('System message must be at the
beginnin…`. Le message complet, retrouvé dans le journal du moteur :

```
Jinja Exception: System message must be at the beginning.
```

**Cause** : le gabarit de Qwen (llama.cpp, minja) refuse tout `system` qui n'est
pas le **premier** message. Reproduit à la demande avec
`messages: [user, system]` → 500. Le portail, lui, ignore déjà les `system`
fournis par le client (`parse_messages`) et place le sien en tête : la requête
venait d'un client qui renvoie son propre prompt système **dans** la conversation.

**Correctif** : normalisation dans LiteLLM, à l'endroit qui voit TOUTES les
requêtes — `async_pre_call_hook` (le mécanisme déjà utilisé pour
`reasoning_effort`). Les messages `system` sont fusionnés en **un seul, en tête** ;
une requête déjà correcte n'est pas touchée. Essai préalable infructueux :
`log_pre_api_call` voit la requête trop tard, le modifier là ne change rien
(mesuré) — le commentaire du code le dit, pour ne pas refaire l'erreur.

Vérifié : la même requête qui renvoyait 500 répond maintenant « Bonjour. », et
trois tests unitaires couvrent le déplacement, la fusion et le cas déjà correct.

## 2026-11-16 (suite 5) — le mode vocal écrit la langue PARLÉE, pas celle de l'interface

Symptôme : en parlant français dans le micro, la transcription sortait en anglais
et le modèle répondait en anglais. Reproduit et mesuré sur le même extrait de
1,5 s :

| requête | résultat |
|---|---|
| `language=en` (ce que faisait le mode vocal) | **« Thank you. »** |
| sans langue (auto-détection) | « Bonjour, je voudrais connaître… » |

**La cause** : `VoiceMode.tsx` forçait `language` à la **langue de l'interface**
(`useLang()`). L'interface étant en anglais, chaque tour partait avec `en` :
Whisper ne traduisait pas, il *transcrivait en anglais* ce qu'il entendait — et
comme le modèle reçoit le texte, il répondait en anglais.

**Correctif** : le mode vocal n'impose plus aucune langue ; Whisper détecte sur
la phrase entière. Le commentaire d'origine (« une phrase courte, trop peu pour
détecter : « Arrête d'expliquer » est sorti en islandais ») est traité autrement :
la dictation écrite, elle, relit un tampon qui grandit — et le service refuse les
clips de moins de 0,3 s. `return_language=True` a été essayé pour mémoriser la
détection d'un tour à l'autre : **transformers 5.20 l'ignore** (le pipeline ne
rend que `text` et `chunks`), donc le verrou a été retiré plutôt que laissé mort.

Vérifié après correction, sur un extrait court et sur la phrase complète : les
deux reviennent en français.

## 2026-11-16 (suite 4) — la recherche web ne dépend plus du modèle

Trois fois signalé, et chaque fois la même cause profonde : **on demandait au
modèle de décider de chercher**. Un modèle qui n'émet pas d'appel d'outil (Edge0,
tout gabarit sans *function calling*) répondait donc « je n'ai pas d'accès
internet » — un MCP n'y aurait rien changé, puisque le modèle n'appelle rien.

**La demande explicite est maintenant déterministe** : quand le message demande
une recherche (`armed.web`), le portail **cherche lui-même**, émet les mêmes
étapes SSE, puis injecte les résultats dans le message de l'utilisateur —
`o.findings`, le seul canal que lit la réponse finale. Mesuré sur Edge0 : 477
jetons de synthèse avec les sources, au lieu d'un refus.

Le motif de déclenchement a aussi été élargi : « faire une recherche internet »
ne correspondait à **aucun** motif (il fallait « recherche **sur** internet »),
et deux nouvelles formulations de l'opérateur sont désormais verrouillées par un
test unitaire, avec la vérification inverse qu'une question ordinaire ne
déclenche pas.

**Et pour les agents hors du portail** : `scripts/mcp-websearch.py`, un serveur
MCP stdio (deux outils, `web_search` et `read_pages`) qui passe par les
conteneurs SearXNG et crawl4ai — rien de publié, `web_net` garde son isolement.
Il répond, listé et testé. OpenCode n'a **pas** de recherche auto-hébergée (ses
cinq fournisseurs exigent une clé payante) mais parle MCP : le branchement tient
en une commande, documentée dans `docs/operations.md`.

## 2026-11-16 (suite 3) — le 40B supprimé, Edge0 145B installé et mesuré

**`qwen38-40b-turbo-brilliance-q4` supprimé partout** : 24 Go de fichiers
(`/root/models/qwen38-40b-turbo-brilliance-q4`), ligne du catalogue, et entrée
LiteLLM. Le disque est passé de 299 à 323 Go libres.

**Edge0 145B NVFP4 — le point qui change tout : ce n'est pas un modèle
llama.cpp.** Le dépôt ne contient pas des tenseurs GGUF mais un format propre
(`experts.bin` 47,6 Go, `model-skeleton.gguf`, `ple-fp8.gguf` 51,2 Go, `mtp/`,
un `model.json`) et un script `start.sh` qui lance **`strata`**, son moteur, un
fork de Strata. llama.cpp ne peut pas l'ouvrir : la demande « lance-le sur
llama.cpp » est donc impossible telle quelle, et c'est le moteur Edge0 qui a été
construit.

Fait, mesuré sur cette machine :

| | |
|---|---|
| moteur | `edge0-strata` compilé pour **aarch64 + CUDA 13 + sm_121** (le CMakeLists mentionne explicitement le GB10/DGX Spark), `edge0-infer` en preset cpu, `.venv` Python |
| modèle | 106 Go téléchargés dans `/root/models/Edge0-145B-NVFP4` |
| service | `edge0-serve.service`, port **8095**, OpenAI-compatible (`/v1/chat/completions`) |
| contexte | **262 144** (natif), `--kv-resident 32768` |
| mémoire libre | **23-24 Go** pendant la génération, avec `--vram-reserve-mib 20480` |
| débit | **21-31 tok/s** seul, **~50 tok/s** à trois requêtes simultanées (elles passent toutes) |
| raisonnement | modèle *thinking* : `chat_template_kwargs {"enable_thinking": false}` pour une réponse directe (vérifié : « Victor Hugo a écrit Les Misérables. ») |

Le levier mémoire n'est pas le contexte : le moteur **remplit** la mémoire libérée
avec des experts (contexte 131k laissait 5 Go libres, contexte 262k en laissait 8).
Le seul réglage qui tient la promesse est `--vram-reserve-mib 20480` : il réserve
20 GiB au système et le moteur dimensionne ses caches sur le reste. Le port 8095
est ouvert à `172.19.0.0/16` et au loopback dans `vllm-restrict.service`, comme
8000/8001/8188, et il écoute hors loopback avec un jeton (`/etc/edge0/api-key`,
0600 — le serveur refuse d'écouter ailleurs sans).

**Edge0 est désormais un moteur du runner** (`edge0`), donc lançable depuis
Admin → Lancer. Trois pièces ont dû être taillées pour que la chaîne tienne :

- le runner construit la commande (`edge0-infer serve --model <dossier> …` avec
  `--api-key-file`, les limites de contexte et la réservation mémoire), et la
  version Rust de l'analyseur refuse une valeur qui commence par `--` : les deux
  réglages `--kv-resident` / `--vram-reserve-mib` sont exposés **en flags de
  premier rang** dans le catalogue et traduits en `--strata-arg` au lancement ;
- la **sonde de disponibilité** envoie le jeton (Edge0 répond 401 sans lui) —
  sans ça le runner ne voyait jamais le modèle prêt ;
- le portail envoie le même jeton à LiteLLM (`api_key`, au lieu du `dummy` des
  autres moteurs) et sa sonde `/v1/models` le porte aussi.

Ce dernier point cachait un piège mesuré en direct : la sonde du portail
répondait 401, si bien que `/api/modelhealth` **gardait le modèle précédent
pendant dix minutes** et le playground envoyait « qwen38-flash-next… » au nouveau
moteur, qui répondait 401 à son tour. Une fois la sonde corrigée, la page affiche
`edge0-145b`, 22,6 tok/s, TTFT 2,4 s.

**Licence** : `edge0-community-model-1.0`, commercial sur demande
(maintainers@example.org), base Qwen3.8-Flash-Next — ce n'est pas une licence libre, à
savoir avant d'en faire le modèle par défaut.

## 2026-11-16 (suite 2) — voix réparée, recherche web vérifiée et accélérée

**Le mode vocal ne parlait plus** : après trois phrases échouées, l'interface
affichait « La voix ne répond pas : la suite s'affiche en texte. » La cause
n'était ni le micro ni la lecture audio : le conteneur `voice` tournait avec
**chatterbox**, alors que la conversation vocale exige **Kyutai** (513 « Le
moteur vocal chargé n'est pas Kyutai TTS » sur chaque phrase — chatterbox répond
404 sur `/api/speak`, qui est un flux PCM brut chez Kyutai et un fichier WAV chez
lui). L'image Kyutai a été construite, le moteur redémarré dessus : `/api/speak`
répond 200 en `application/octet-stream`.

**La recherche web fonctionnait** — vérifié avec la phrase exacte de l'opérateur
(« vas rechercher sur internet la date de a la quelle les election présidentiel
de 2027 on lieu en france »), elle déclenche bien l'outil et rend les bonnes
dates, sources officielles à l'appui. Deux tests unitaires le verrouillent
désormais (la phrase déclenche ; une question ordinaire ne déclenche pas).

Ce qui la faisait *paraître* cassée : **le délai**. SearXNG répondait en 1,65 s,
le crawl de 4 pages coûtait 6,4 s, et 20 000 caractères de pages étaient injectés
dans le modèle au tour suivant — TTFT mesuré **16,7 s**. Réglages : SearXNG mis à
jour (2026.11.15, **0,52 s**), budget resserré à **3 pages / 4 000 car/page /
9 000 au total**, `page_timeout` 10 s (une page qui ne se stabilise jamais ne
bloque plus la recherche), client HTTP partagé. TTFT ramené à **11,7 s**.

Reste 11,7 s : la lecture des pages domine, et c'est le prefill des pages
trouvées qui coûte le plus. Descendre plus bas veut dire injecter moins de
texte — un arbitrage à faire à l'usage, pas en aveugle.

## 2026-11-16 — latences : de ~100 ms à quelques ms, et un vrai bug au passage

Objectif demandé : 20 ms maximum partout. Mesure avant (médiane, 5-7 tirs par
route, session réelle) :

| endpoint | avant | après |
|---|---|---|
| `/api/home` | 137 ms (max 355) | **1,0 ms** |
| `/api/search` | 252 ms | **2,3 ms** |
| `/api/running-models` | 65-105 ms | **3,7 ms** |
| `/api/keys` | 85 ms | **1,0 ms** |
| `/api/health` | 85 ms | **2,8 ms** |
| pages (14 routes) | 21-82 ms | **14,8-23,6 ms** |

**La cause principale n'était pas la base ni le réseau** : six chemins chauds
construisaient un `reqwest::Client` **à chaque appel**. Ce constructeur initialise
le backend TLS et un pool de connexions, ce qui coûte ~30 ms ici — deux clients
par `/api/health` en faisaient 85. Ils partagent maintenant un client unique
(`sidecars::http()`), avec les mêmes délais appliqués **par requête**.

Trois caches courts, chacun justifié par un usage réel : `/api/home` 15 s (le
tableau de bord est interrogé toutes les 5 s et agrège dix sondes plus deux
requêtes PostgreSQL), `/api/keys` 5 s (LiteLLM `/user/info` par page),
`/api/search` 60 s (un aller-retour Hugging Face par frappe).

**Un bug de production trouvé par la mesure** : la page `/ocr` répondait **500**.
`new DOMParser()` était appelé pendant le rendu serveur, où Node ne l'a pas —
« DOMParser is not defined ». Les deux fonctions concernées sont désormais
protégées (`typeof DOMParser === "undefined"`), avec un repli texte côté serveur.

**Un test a rattrapé mon propre cache** : après création d'une clé, la liste
servie venait du cache et n'affichait pas la clé « montrée une seule fois ». Les
écritures (création, révocation) **invalident** désormais l'entrée de ce compte ;
le parcours est vert.

Reste au-dessus de 20 ms : `/` (25-33 ms) et `/image` (23-30 ms). Ce n'est plus
la donnée — elle est à 1-2 ms — mais le rendu serveur de Next lui-même : la page
la plus simple (`/admin`) mesure 14-16 ms. Descendre plus bas demanderait de
rendre ces pages statiques, au prix de leur fraîcheur ; non fait sans accord.

## 2026-11-16 (suite) — moteurs et paquets à jour

| | avant | après | vérification |
|---|---|---|---|
| **llama.cpp** | v0.8.0-dev (8642541) | **v1.0.0** (b1b770d, 2026-11-13) | **23,5-24,2 tok/s contre 16,2** (+45 %), 3 × 262 144, vision OK, **RSS anonyme 0,4 Go** |
| **vLLM** | 0.32.0 | **0.33.0** | `vllm --version` |
| **LiteLLM** | 1.106.6 | **1.109.1** | chat, liste des modèles, callback d'activité (1 pendant / 0 après) |
| **npm** | astryx 0.7.4 | **0.7.16**, stylex 0.19.2, eslint 10.15 | `tsc` 0, `eslint` 0, **78/78 tests**, build OK |
| **apt** | — | rien à installer | `apt list --upgradable` vide |

llama.cpp gagne **45 % de débit** sur le modèle servi sans rien changer d'autre :
mêmes sessions, même vision, même empreinte mémoire — le `--lazy-mode on` qui
avait réglé les 27 Go fonctionne toujours sur cette version. Un pseudo-flag
`--llama-v100` a été ajouté à côté de `--llama-v080` pour pouvoir revenir en un
relancement.

**Volontairement non montés** : les venvs `exl3` et `kyutai` (52 et 48 paquets en
retard). `exllamav3 1.5.3` est **compilé** contre `torch==2.13.0` — ses propres
métadonnées disent de fixer la version exacte — et `kyutai` tourne en
`torch 2.13.0+cu130` ; un `pip install -U` en masse casserait l'extension compilée
et le sidecar vocal. C'est une migration à tester, pas une mise à jour.

## 2026-11-15 — le SSO ne repaie plus l'annuaire à chaque connexion

Symptôme rapporté : ~10 s pour se connecter en SSO. Mesuré dans les journaux
d'accès de Traefik : **5,03 s pour le seul callback** `/api/oauth2-redirect`
(les appels OIDC — découverte, token, JWKS, userinfo — ne pèsent que ~0,2 s
chacun, soit 0,8 s au total).

Le coût était **l'annuaire LDAP**, interrogé à chaque connexion pour résoudre
l'identité SSO : un bind de service coûte **1,9 s** (0,6 s quand le mot de passe
est refusé, 48 ms pour une recherche anonyme) — c'est la vérification du mot de
passe côté annuaire, pas le réseau. `resolve_sso_identity` faisait ce bind, deux
recherches et un unbind, à chaque login.

**Correctif** : l'identité résolue est mise en cache (table `sso_identities`,
`sub` comme clé) pour **une heure**. Une entrée fraîche répond sans réseau ; une
entrée périmée est servie immédiatement et **rafraîchie en tâche de fond**. Seul
un `sub` jamais vu paie les 1,9 s. La fenêtre d'une heure borne aussi le délai
pendant lequel un administrateur rétrogradé dans l'annuaire garde ses droits.

Vérifié : 176 tests verts (dont un nouveau qui prouve qu'une entrée en cache
répond sans toucher l'annuaire, avec une URI LDAP injoignable), clippy sans
nouvel avertissement, déploiement en place.

## 2026-11-14 (suite 2) — l'avis SQLite ne se corrige pas par sqlx

Le garde-fou de dépendances signalait `libsqlite3-sys 0.30.1`
(CVE-2026-119375, « patched in >=0.39.0 »). J'avais annoncé que `sqlx 0.9`
réglerait ça : **c'était faux, et vérifié comme tel.**

`sqlx-sqlite 0.9.0`, la dernière version publiée, déclare
`libsqlite3-sys = ">=0.30.1, <0.38.0"` — sa borne **supérieure** est en dessous
de la version corrigée. Monter sqlx (essayé : 0.9 ramène 0.30.1), ajouter une
dépendance directe 0.40, ou patcher ne changerait rien au crate effectivement
lié. Aucune version publiée de sqlx ne permet d'atteindre 0.39+.

C'est donc un cas « pas de correctif disponible », comme `rsa` : consigné dans
`check-deps.py` **avec la mesure** (la contrainte exacte de sqlx-sqlite), pas
avec une promesse. Le jour où sqlx relève sa borne, l'exception devient
inutile et le garde-fou échoue exprès — c'est ce qu'il fait pour toute excuse
périmée.

Au passage, la migration `sqlx 0.9` a été menée jusqu'à la compilation pour
mesurer : 26 sites refusés par son nouveau garde-fou anti-injection, tous des
**identifiants internes** (noms de tables/colonnes constants) avec des valeurs
liées. La migration aurait été saine, mais elle ne servait à rien ici : annulée,
`portal-rs` reste en sqlx 0.8.6.

## 2026-11-14 (suite) — retour au 3.8-Flash-Next, et le 27B s'en va

Erreur de ma part, corrigée : la consigne était de **garder Flash-Next** et de
supprimer le **qwen38-27b**, pas de remplacer Flash-Next. État final :

| | |
|---|---|
| servi | `qwen38-flash-next-Abliterated-Uncensored` (IQ3_S, 79 Go) |
| sessions | 3 × 262 144 (196 608 in / 65 536 out) |
| **vision** | ✅ `--mmproj mmproj-Qwen3.8-Flash-Next-BF16.gguf` — le projecteur était **gated** jusqu'ici, il est maintenant accessible et vérifié (« Je vois un cercle rouge sur fond blanc ») |
| supprimé | `qwen38-27b-turbo-fable-cold-fusion-q8` (30 Go) et ses entrées catalogue/LiteLLM |
| conservé | le 40B Q4 (24 Go), en catalogue mais non servi — dis-moi s'il doit partir |

Le modèle reste servi avec `--chat-template-kwargs {"enable_thinking":false}` :
sans ça, « say ok » avec 16 jetons renvoyait un **contenu vide** (la réflexion
mangeait le budget), ce qui cassait le parcours « API keys » — une clé passe par
LiteLLM, donc pas par le portail qui désactive la réflexion lui-même.

Le téléchargement a coûté 84 Go et la place est rendue par la suppression du 27B :
286 Go libres.

## 2026-11-14 — modèle servi : Qwen3.8-40B Turbo-Brilliance

`DavidAU/Qwen3.8-40B-Ultimate-Heretic-Uncensored-Turbo-Brilliance-50x-AGI-NEO-GGUF`
en **Q4_K_M** (24 Go), avec son projecteur vision `mmproj-F16` : **l'image
fonctionne**, vérifiée de bout en bout par l'API (« Je vois un cercle rouge sur
un fond blanc »). Catalogue, LiteLLM et `auto-model` sont alignés sur
`qwen38-40b-turbo-brilliance-q4` ; l'ancien `qwen38-flash-next-Abliterated-Uncensored`
(IQ3_S, 79 Go) et ses entrées sont supprimés — **79 Go rendus**, 337 Go libres.

**6 sessions de 256k, comme demandé.** Le cache KV de ce modèle coûte
~125 Kio/jeton (mesuré), donc 6 × 262 144 jetons demanderaient 192 Go en f16 :
impossible sur 121 Go. La seule voie était de **quantifier le cache KV**
(`--cache-type-k q4_0 --cache-type-v q4_0`), ce qui le divise par 4 :

| | f16 | **q4_0** |
|---|---|---|
| cache pour 6 × 256k | ~192 Go | **~48 Go** |
| mémoire libre | — | **35 Go** |
| débit | 7,0 tok/s | **7,0 tok/s** |

La crainte documentée (KV quantifié = effondrement du débit, mesuré sur
Flash-Next en 2026-09 : 0,2 tok/s) **ne se reproduit pas ici** : le décodeur de ce
modèle lit le cache quantifié au même rythme. Configuration retenue :
`--ctx-size 1572864 --parallel 6 --kv-unified --kv-unified-per-slot 262144
--cache-type-k q4_0 --cache-type-v q4_0 --n-predict 65536`.

Débit : 7,0 tok/s contre 16,2 pour l'ancien MoE — c'est le prix d'un modèle
**dense** de 40B (24 Go lus par jeton), pas un réglage.

C'est un modèle de **raisonnement**, et ça casse les clients naïfs : avec un
`max_tokens` court (`"say ok"` + 16 jetons), la réflexion mange le budget et
`content` revient **vide**. Le parcours « API keys » l'a attrapé (la clé passe
par LiteLLM, donc pas par le portail qui, lui, désactive la réflexion). Corrigé au
niveau du serveur, pas du client :
`--chat-template-kwargs {"enable_thinking":false}` — JSON compact, sinon
l'analyseur d'arguments du runner le couperait en deux. « say ok » rend « ok » en
2 jetons, et la vision continue de répondre (« Un cercle rouge. »). Un client qui
veut la réflexion la redemande par requête.

## 2026-10-30 — documentation et captures à jour

Le jeu de captures publié est **refait de zéro** avec l'interface actuelle
(Astryx 0.7.4), en **anglais** et en **thème sombre** : 13 pages, 3200×2000,
compte de démonstration, aucune donnée personnelle (le contrôle OCR de
`scripts/screenshots.py --verify` le prouve image par image).

Trois défauts trouvés en les refaisant, tous corrigés :

- **la page Voix ne pouvait pas se capturer**, et pour une vraie raison : le
  sidecar échouait au chargement du modèle
  (`PermissionError: /app/hf_cache/token`). Les sidecars tournent en root avec
  `--cap-drop ALL`, donc root **perd `CAP_DAC_OVERRIDE`** et ne peut plus lire un
  fichier `0600` appartenant à `vllmrunner` avec un masque ACL à `---`. Le token
  passe à `root:root 0600`, l'ACL est retirée, le modèle charge sur CUDA ;
- **le relais ComfyUI mourait à chaque démarrage** : `BindsTo`/`PartOf`
  propagent STOP et RESTART, jamais START. `comfyui.service` porte désormais
  `Wants=comfyui-relay.service` — c'est ce qui a rendu la vidéo morte pendant
  deux semaines sans que ComfyUI soit en cause ;
- **le script capturait des réponses à moitié écrites** : il s'arrêtait sur un
  écran stable, or rien ne bouge pendant le prefill. Il attend maintenant la
  disparition des verbes du indicateur de réflexion (« Simmering », « Waffling »…,
  la liste de `lib/i18n.tsx`).

Docs mises à jour : moteurs (pseudo-flags restants, builds supprimés),
`--lazy-mode on` et son tableau de mesures, sessions simultanées et la limite
3 sessions + sidecars, timeout et message d'erreur de la sauvegarde S3, deux
nouveaux pièges dans `troubleshooting.md` (relais ComfyUI, token HF de la voix),
la vidéo comme modèle d'API dans `features.md` et le README.

## 2026-10-29 (suite 9) — crawl4ai 0.9.5 et @astryxdesign 0.7.4

- **crawl4ai 0.9.4 → 0.9.5** (digest réépinglé). Vérifié par le parcours
  « web search » : recherche, progression SSE, réponse et sources citées.
- **@astryxdesign 0.1.9 → 0.7.4** (core, theme-neutral, cli). Six versions
  majeures de retard sur le système de design : la casse s'est limitée à
  **3 erreurs de type**, corrigées en trois lignes —
  `TextArea` n'accepte plus `style` mais **`controlStyle`** (2 sites), et
  `useResizable` renomme `minSizePx`/`maxSizePx` en **`minSize`/`maxSize`**.
  `tsc` 0, `eslint` 0, 78/78 tests, build OK, et les écrans vérifiés à l'image
  (accueil, playground, admin).

**Un test à ajuster, pas un bug** : astryx 0.7 marque l'onglet actif avec
`aria-selected="true"` + `aria-current="true"`, là où 0.1 mettait
`aria-current="page"`. Le parcours admin vérifiait la chaîne exacte. Il accepte
désormais les deux — le point à tester est que l'onglet soit SÉLECTIONNÉ, pas
l'orthographe de l'attribut.

## 2026-10-29 (suite 8) — le gros chantier : tout mis à jour

| composant | avant | après | preuve |
|---|---|---|---|
| **LiteLLM** | 1.106.5 | **1.106.6** | chat + callback d'activité (1 ligne pendant, 0 après) |
| **SearXNG** | 2026.10.7 | **2026.10.29** | conteneur recréé, recherche via le portail |
| **`zip` (Rust)** | 2.x | **9.x** | 3 avis RUSTSEC fermés, 175 tests verts |
| **ASR (image)** | torch 2.10.0 | **torch 2.14.1**, fastapi 0.162, uvicorn 0.54 | transcription réelle |
| **image-gen (image)** | torch 2.10.0 | **torch 2.14.1**, fastapi 0.162, uvicorn 0.54 | image générée (chat roux) |
| **eslint** | 9.39.5 | **10** | `eslint . --max-warnings 0` : 0 |
| **@types/node** | 20.x | **26.x** | `tsc --noEmit` : 0 erreur |

Détails qui ont coûté du temps et valent d'être écrits :

- **numpy est bloqué par le socle de l'image.** L'ASR part de
  `nvidia/cuda:13.0.3-runtime-ubuntu22.04`, donc **Python 3.10** : numpy 2.5 exige
  3.11+. La version la plus haute possible reste **2.2.6**. Le bump a échoué en
  construction, pas en production.
- **torch 2.14.1 est le plafond de l'index cu130** (2.15 n'existe qu'en cu132 sur
  PyPI). Les images gardent donc cu130, cohérentes avec leur base CUDA 13.0.
- **`zip` 9 change deux signatures** : `entry.name()` renvoie désormais un
  `Result<Cow<str>>` (UTF-8 invalide possible), ce qui a aussi fait tomber
  l'inférence de type du tuple et cassé le test du magasin de compétences.
  Adapté aux trois endroits, et les trois entrées d'exception de
  `check-deps.py` ont été retirées — le garde-fou refuse une exception devenue
  inutile, c'est exactement ce qu'on lui demande.

**Correction vérifiée** : le premier test des sidecars a tourné sur les
**anciens conteneurs** (torch 2.10, fastapi 0.141) — l'image reconstruite sous un
autre tag n'était pas celle que les scripts de recréation lancent
(`whisper-asr:turbo-cu130`, `ai-platform-image-gen`). Après recréation, les
conteneurs portent bien torch **2.14.1+cu130** / fastapi **0.162.0**, et les deux
fonctionnent (transcription réelle, image du phare). Le piège est écrit dans
`docs/operations.md`.

- **Restent volontairement en attente** : `@astryxdesign/*` 0.1.9 → **0.7.4**
  (majeur du système de design utilisé partout : c'est une refonte à tester
  écran par écran, pas un `npm install`), et les images Docker postgres/crawl4ai
  (même version upstream, aucun gain).

## 2026-10-29 (suite 7) — 3 sessions assumées, et ce qu'elles coûtent

`--ctx-size 786432 --parallel 3 --kv-unified --kv-unified-per-slot 262144` :
**3 sessions de 262 144**, contrat par session inchangé (196 608 / 65 536),
binaire v0.8.0 + `--lazy-mode on`, 28-32 Go libres.

Ce que la mesure impose de savoir :

- **Les sidecars image et vidéo ne peuvent plus démarrer.** À 28-32 Go libres,
  la garde mémoire refuse le sidecar FLUX (~15 Go) : le portail répond avec son
  avis honnête `image_service_off` (« service arrêté, mémoire insuffisante ») au
  lieu de lancer le chargement qui avait provoqué `NV_ERR_NO_MEMORY` le
  2026-10-29 à 18:34 (modèle tué, driver en échec).
- **Le parcours de validation « image » passe donc avec cet avis** : le chemin
  est marqué « not validated » tant que le sidecar ne peut pas démarrer. Ce n'est
  pas un test contourné, c'est le comportement voulu quand la mémoire manque.
- **3 sessions et les sidecars image/vidéo s'excluent** sur 121 Go : le pool KV
  de 786 432 jetons prend ~20 Go de plus que celui de 2 sessions. Pour récupérer
  l'image, il faut repasser à `--parallel 2 --ctx-size 524288`.

## 2026-10-29 (suite 6) — paquets des services mis à jour

- **ComfyUI** : `c44dea1` (2026-08-04) → **`fd7639f` (2026-10-29)**, dépendances
  Python réinstallées dans son venv (`pip` y était absent : `ensurepip` d'abord).
  Conséquence non prévue : **torch est passé de 2.13.0+cu130 à 2.15.0+cu132**.
  Vérifié par une génération réelle après la mise à jour : soumission acceptée
  (`node_errors` vide), prompt exécuté, MP4 de 1,9 Mo récupéré par l'API.
- **Rust** (`portal-rs`, `vllm-runner-rs`) : `cargo update` en version patch
  (zip 2.4.2 → 2.6.1, tokio 1.53.3 → 1.54.1, zerovec-derive…). Tests verts
  (175 + 15), clippy sans avertissement, `check-deps.py` toujours vert (les avis
  `zip` restent non corrigeables sans la 9.x, consignés avec leur raison).
- **Frontend** : `npm update` dans les bornes semver (astryx 0.1.8 → 0.1.9,
  stylex 0.19.0 → 0.19.1, katex 0.18.7 → 0.18.10, thinking-orbs 0.3.1 → 0.3.2).
  `tsc` 0 erreur, `eslint` 0 avertissement, **78/78 tests**.

**Restent volontairement en attente** (chacun demande sa propre reconstruction et
son test fonctionnel, pas un `update`) : les images des sidecars épinglent
`torch==2.10.0`, `fastapi==0.141.1`, un commit git de diffusers — les bouger est
une migration, pas une mise à jour ; les images Docker (LiteLLM, SearXNG,
crawl4ai) sont épinglées par digest ; et les montées majeures npm (eslint 10,
@types/node 26, @astryxdesign 0.7) ou Rust (zip 9) sont des migrations à part.

**Et une mesure qui contredit la demande de 3 sessions** : avec
`--parallel 3 --ctx-size 786432`, il ne reste que 35 Go libres, et le parcours
« image » (sidecar FLUX, ~15 Go) a fait tomber la box en `NV_ERR_NO_MEMORY` —
le modèle servi a été tué. Retour à 2 sessions (43 Go libres) : parcours verts.
Trois sessions et les sidecars image/vidéo ne tiennent pas ensemble sur 121 Go.

## 2026-10-29 (suite 5) — 3 sessions de 262 144 au lieu de 2

`--ctx-size 786432 --parallel 3 --kv-unified --kv-unified-per-slot 262144` :
trois sessions de 256k au lieu de deux, contrat par session inchangé
(196 608 entrée / 65 536 sortie).

| | 2 sessions | **3 sessions** |
|---|---|---|
| session | 262 144 | 262 144 |
| RSS anonyme | 0,4 Go | **0,4 Go** |
| mémoire libre | 39 Go | **35 Go** |
| débit | 17,2 tok/s | **16,2 tok/s** |

Le passage à 3 sessions coûtait 5,5 tok/s en septembre, quand le cache KV
débordait en mémoire hôte avec l'ancien binaire. Avec v0.8.0 + `--lazy-mode on`,
le coût est de ~6 % : 4 Go de mémoire et 1 tok/s, sans falaise.

## 2026-10-29 (suite 4) — la vidéo exposée via LiteLLM

`POST /v1/videos`, `GET /v1/videos/{id}`, `GET /v1/videos/{id}/content` —
modèle `video` (`mode: video_generation`), derrière la clé utilisateur, traduits
par le portail sur le workflow ComfyUI existant. Vérifié de bout en bout : id
rendu, `queued → in_progress → completed`, MP4 de 376 Ko téléchargé à travers
LiteLLM.

**Deux surprises, mesurées :**
- LiteLLM envoie un **formulaire** (pas du JSON) sur `/v1/videos`
  (« Expected request with `Content-Type: application/json` » → 415) ;
- son `VideoObject` type `seconds` en **chaîne** (« Input should be a valid
  string » avec un flottant).

**Et le vrai coupable de la vidéo cassée depuis deux semaines** :
`comfyui-relay.service` — le socat 172.19.0.1:8188 → 127.0.0.1:8188, seul chemin
du portail vers ComfyUI — était **arrêté et désactivé depuis le 15/10 13:41**.
Réactivé et `enable` : la vidéo refonctionne aussi pour la page existante.

## 2026-10-29 (suite 3) — anciennes versions supprimées

Supprimés (37 Go récupérés) : `atomic-llama`, `llama-cpp-upstream`,
`llama-cpp-k2horizon`, `llama-prism`, `venvs/vllm025`, `venvs/vllm-028`,
`venvs/vllm-next`, `venvs/vllm-nightly`.

**Conservés** : `llama-cpp-v080` (le binaire servi), `venvs/vllm-032`, et
`llama-cpp-clef/llama-b11936` — le moteur des décisions tourne dessus, ce n'est
pas une « ancienne version » mais un binaire dédié.

Les pseudo-flags qui pointaient sur les binaires supprimés (`--llama-k2`,
`--llama-next`, `--llama-prism`, `--llama-atomic`, `--vllm-025/027/028/nightly`)
ont été retirés de l'allowlist du runner **et** du bloc `paths.env` d'`install.sh` :
un flag qui pointe sur un fichier absent échoue au lancement avec un message
trompeur, mieux vaut qu'il n'existe plus. Restent `--llama-v080` et `--vllm-032`,
qui pointent sur ce qui est installé.

## 2026-10-29 (suite 2) — les 27 Go de v0.8.0 supprimés : `--lazy-mode on`

`qwen4exp` pinne le tenseur `per_layer_token_embd.weight` (iq4_nl, 27 Go) hors du
GPU : son noyau `get_rows` exige `ne[0] % QK_K == 0`, ce tenseur ne l'est pas, et
le chargeur le pose alors en mémoire **anonyme** (RSS 28 Go). Le forcer sur CUDA0
fait tomber la box sous earlyoom (mesuré deux fois, SIGTERM sur `llama-server`).

La réponse est dans le dépôt amont (issue **ggml-org/llama.cpp#29932**, ouverte,
`qwen4exp: per_layer_token_embd is CPU-pinned`) : `-lzm on` /
`--lazy-mode on` lit les lignes de ce tenseur **à la demande depuis le fichier**
au lieu de le garder résident.

Mesuré sur la box, v0.8.0, mêmes args par ailleurs :

| | v0.8.0 | v0.8.0 + `--lazy-mode on` |
|---|---|---|
| RSS anonyme | 27,2 Go | **0,4 Go** |
| mémoire libre | 18 Go | **42 Go** |
| chargement | 72 s | **16 s** |
| débit | 18,3 tok/s | 17,2 tok/s |

Le prix est d'environ 10 % de débit ; le gain est de 26 Go. C'est la configuration
retenue par défaut (écrite dans `model_configs.vllm_args`), et `--lazy-mode` /
`--load-mode` sont dans l'allowlist du runner pour rester utilisables.

## 2026-10-29 (suite) — llama.cpp v0.8.0 devient le défaut, sans le forçage GPU

- **v0.8.0 par défaut.** Le nom du modèle servi est désormais l'identifiant du
  catalogue (`--alias`), pas `local:…` : c'est ce qui faisait répondre LiteLLM
  « Invalid model name » (400) et affichait `local:qwen38-…` dans l'interface.
  Mes relances manuelles envoyaient `model` au lieu de `model_name` — la console,
  elle, envoie le bon champ ; le lancement passe donc par elle.
- **Le forçage `--override-tensor per_layer_token_embd\.weight=CUDA0` a été
  essayé et retiré** : il met bien les 79 646 Mio du modèle sur le GPU (au lieu
  de 52 180 + 27 466 en mémoire hôte), mais avec le cache KV 2×262144 la box
  passe sous le seuil d'earlyoom, qui **tue llama-server** (mesuré : 04:01:54,
  SIGTERM, VmRSS 13 Go). La configuration qui survit est celle par défaut :
  le tenseur iq4_nl reste en mémoire hôte, RSS 27 Go, 18 Go libres.
- `--override-tensor` reste autorisé dans l'allowlist du runner : c'est un outil
  de diagnostic mesuré, pas une option de production sur cette machine.

## 2026-10-29 — engines updated, previous builds kept

- **llama.cpp v0.8.0 built** (`/root/llama-cpp-v080`, tag v0.8.0, CUDA sm_121) and
  reachable as `--llama-v080`. Measured against the served build before any
  switch: **18.3 tok/s** (vs 19.1) but **28 GiB of pageable host RSS** (vs 1.65)
  and **17 GiB free instead of 38** — the exact pattern that got 0.5.0 rolled back
  on 2026-09-25. The default stays on `atomic-llama`; the new build is one flag
  away and the old one is `--llama-atomic`.
- **vLLM 0.32.0 installed** (`/root/venvs/vllm-032`, torch 2.14.1+cu130) and
  verified by serving a real model (Qwen2.5-0.5B-Instruct answered). It is now the
  default `VLLM_BIN`; `--vllm-028` rolls back to the previous one.
- Neither upgrade touches `.env`: the defaults moved in
  `/etc/vllm-runner/paths.env`, which the unit loads after it.
All notable changes to this project are documented here.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
the project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

While the version is `0.x`, a **breaking change in the portal's HTTP contract, the
`.env` variable set, or the deployment layout bumps the minor number** (`0.1` →
`0.2`), not the major one: the platform is in production and self-hosted, so the
major number stays at `0` until the contract is declared frozen.

How a release is cut: the notes below are written **before** the tag, then
`scripts/release.sh X.Y.Z` bumps `dgx-portal-frontend/package.json`, commits,
creates the annotated tag `vX.Y.Z` and pushes it. `.github/workflows/release.yml`
publishes the GitHub Release from the section of this file — so the release body
and this file can never disagree. `scripts/release.sh --check` (also run by CI)
fails if `package.json` and the newest version here have drifted apart.

### Added

- **Decisions — a decision model, its page and its API**: Cloudflare **Clef**
  (`bartowski/Cloudflare_clef-GGUF`, `Q4_K_M`) answers typed questions — yes/no,
  one option out of a list, a score on a scale — and returns probabilities
  instead of text. New `/decisions` page (state as text or JSON, the three
  question types, probabilities and confidence), a capability card on the home
  page, a backend card in **Admin → Models** and a **Decisions** tab in the
  catalog. On the API: `POST /v1/systemone` and `POST /v1/decisions`, model
  `clef-q4km`, with the existing keys, budgets and spend logs.
- **The decision engine is a second `llama-server`** on its own port (`8002`),
  started and stopped explicitly (`/decisions/{status,start,stop,logs}` on the
  runner). It never replaces the chat model: the same memory floor refuses the
  start instead, and the runtime guard kills only its own process.
  `LLAMA_BIN_DECISIONS` lets a build that knows Clef (llama.cpp **b11430+**,
  `/v1/systemone`) serve it without upgrading the binary serving chat.
- **`reasoning_effort` is honoured**: an agentic client that asks for thinking
  through `reasoning_effort` used to be silently ignored (the chat template
  never reads it). A LiteLLM callback turns a requested effort into
  `enable_thinking: true`; an explicit `enable_thinking` always wins.

### Changed

- **Flash Next served with 2 slots, not 3 (measured).** At
  `--ctx-size 786432 --parallel 3` the KV pool does not fit beside the 83.86 GiB
  of IQ3_S weights: 21 GiB free, **5.5 tok/s**, and the reasoning/search/image
  journeys timing out. At `--ctx-size 524288 --parallel 2` (same 262 144
  per-slot window, same 196 608/65 536 advertisement): 38 GiB free,
  **19.1 tok/s**, journeys green. One session fewer is the trade.
- **Two Rust advisories fixed, `dotenv` retired.** `rustls-webpki` 0.103.16 and
  `webpki-roots` 1.0.11 (both patch-level, `cargo test` green) close
  RUSTSEC-2026-0382 and RUSTSEC-2026-0381. `dotenv` (unmaintained since 2021)
  becomes `dotenvy` in the portal, and the **unused** declaration is dropped
  from `vllm-runner-rs`. Five advisories remain, none fixable here: each is
  listed with its reason in `scripts/check-deps.py`.
- **`Dockerfile.portal-rs` pins its two base images by digest**
  (`rust:1.99`, `debian:bookworm-slim`): they were the only unpinned bases of
  the repository, and Dependabot does not watch that file. Verified by building
  the image.

- **Both chat models replaced (2026-10-28, night window).**
  - **`qwen38-flash-next-Abliterated-Uncensored`** replaces
    `qwen38-flash-next-uncensored`: `DavidAU/Qwen3.8-Flash-Next-Abliterated-Uncensored-Turbo-Brilliance-50x-Reasoning-Instruct-GSQ-RCO-GGUF`,
    **IQ3_S** — the only quant published in that repo, in two shards
    (55.06 + 28.80 GB). Arch `qwen4exp`, native 262 144, served with 3 slots of
    262 144 (`n_slots = 3, kv_unified = true`, measured). The old folder
    (89.5 GB) is deleted.
  - **`qwen38-27b`** keeps its alias but changes weights, engine and arguments:
    `DavidAU/Qwen3.8-27B-TURBO-Fable-Cold-Fusion-735-882-Heretic-Uncensored-NEO-CODER-MAX-MTP-GGUF`,
    **Q8_0** (30.24 GB) + `mmproj-F16.gguf`, **llama.cpp instead of vLLM**. The
    vLLM flags are translated to their llama.cpp equivalents
    (`--max-model-len` → `--ctx-size 1048576 --parallel 4`, tool calls via
    `--jinja`, vision via `--mmproj`). **DFlash is dropped**, and that is not a
    choice: the draft is safetensors-only and vLLM-specific. The `-MTP` variant
    was measured — llama.cpp ignores its MTP block. The old NVFP4 weights
    (24 GB) are deleted.
  - LiteLLM keeps both aliases; the stale `qwen38-flash-next-uncensored` route is
    removed.

## [Unreleased]

- **LiteLLM pinned to `v1.104.3`** (was `1.104.0`): the decision routes exist
  from `1.104.2` and the self-hosted `hosted_vllm` decision provider from
  `1.104.3`. Re-verified after the bump: the `dgx_inflight` callback still
  tracks chat requests (one row during a call, none after); decision calls do
  not go through the chat hooks.
- **The host perimeter admits `8002`** like `8000`/`8001` on the docker bridge,
  and drops it on the VPN — a second engine must not widen the surface.

### Fixed

- **`scripts/check-tools.sh` dies without `HOME`** (systemd units, stripped
  shells): the home is now resolved with `getent`.

- **Admin can delete requests and notifications**: model and budget requests
  leave the queue with « Supprimer » (no notice goes to the requester), and any
  user can remove one notification from the bell.
- **S3 storage in Admin → Config**: endpoint, region, bucket, prefix and keys of
  any S3-compatible service (Garage, MinIO, AWS), with a « Tester » button that
  writes, reads back and deletes a probe object. The secret key is write-only.
- **Admin → Config « Stockage et sauvegardes »**:
  - generated files (images, videos, OCR scans, voice audio) on the local
    volume or on S3. Switching changes where new files go; existing files stay
    readable wherever they are, and « Migrer » moves them in the background
    (verified copy before each deletion, progress shown);
  - backups to the local volume, S3 or both, with a retention for each
    (1-365 archives, default 7), and the result of the last run.
  Conversations stay in the portal database, which every backup includes.
- **Leaderboard** (page Classement):
  - two more metrics, **requests** and **tokens per request**, which tell
    « many small questions » from « few huge documents »;
  - a **model filter**, and each account's top models under its name;
  - **by group** (local and directory groups; an account counts in each);
  - « **ce que ça aurait coûté** »: the consumption at a reference commercial
    price per million tokens, set in Admin → Config (« Classement »);
  - an **activity heatmap** (day of the week × hour, the viewer or the
    platform), **records and streaks** (biggest days, longest and current
    streaks, first on each model);
  - **appear anonymously**: name and avatar hidden from the other users (not
    from oneself nor the admins), records included;
  - for admins: the **budget used** per account, a **CSV export**, and any
    account's detail (per model, per day) — each user can open their own.
- The nightly backup runs the **orphan sweep** of generated files again (files
  whose database row is gone, after 7 days) — on the volume and on S3.

### Changed

- **Rust migration, phase 0** (`docs/rust-migration.md`): the plan and its
  rules; `docs/rust-routes.md`, the inventory of the 175 routes with their
  phase, generated by `scripts/routes-inventory.py` and checked by the
  validation (1.13) and the CI; `scripts/compare-backends.py`, which replays
  the read routes of a phase on two backends with one session; and the
  frontend's switch (`lib/backend.ts`), which sends the prefixes listed in
  `migration/rust-routes.txt` to `DGX_RUST_URL`. Nothing moves until a prefix
  is listed: everything stays on Flask.
- **Sessions are server-side**: the `session` cookie is an opaque random
  token, the data lives in the `web_sessions` table (keyed by the token's
  SHA-256, never the token itself). The token is renewed at every login,
  logging out deletes the row, and a visitor who never logs in keeps a 2 h
  row only. An existing signed cookie is converted on its next request:
  nobody is logged out by the upgrade. First step of the Rust migration
  (another service can read a session without Flask's cookie format).
- `scripts/backup.sh` follows Admin → Stockage instead of a fixed S3 bucket:
  the upload runs inside the portal (the bucket keys never leave it), a failed
  upload keeps the archive locally and reports the failure, and `state.json`
  keeps the time of the last good backup on a failed run. s3cmd and
  `DGX_S3_BUCKET` are no longer used by the backups (the log shipping still
  uses s3cmd).
- Validation 4.4 checks the backups where Admin → Stockage sends them.
- The page sweep journey fails on a page calling a missing or failing API
  route (404/5xx), not only on React errors.
- S3 calls retry a transient refusal (400/403/5xx, 4 attempts in ~5 s): HEAD
  answered 403 on about a quarter of the calls in bursts behind a proxy, on
  objects that exist.

### Removed

- The Python runner (`vllm-runner/runner.py`, `sidecars.py`, `launch_env.py`):
  the Rust daemon `vllm-runner-rs` is the only runner. `systemd/vllm-runner.service`
  and `install.sh` build and install it.
- The migration tooling that compared the two runners or the Flask and Rust
  backends (`vllm-runner-rs/tools/`, `scripts/compare-backends.py`,
  `scripts/parity-bench/`). The Rust parity tests keep their recorded fixtures.
- 43 unreachable English strings in `lib/i18n.tsx`, and an unused Rust module.

- `monitoring/backup.py`: no unit ran it any more; its orphan sweep moved to
  `dgx-portal/media_store.py`.

- **Music generation.** The `/music` page, its routes (`/api/music/*`,
  `/music/file/*`, `/admin/music/*`), the `music` sidecar and its image, the
  runner's `/music/*` endpoints, the scoped sudo rule, `music_net` and
  `MUSIC_URL` are gone. Existing deployments drop the `music_jobs` table at the
  next start; the generated tracks (`data/music_files`) and the host's
  `music` container, image and model cache can be deleted by hand.

### Breaking (deployment)

- **LDAP, SSO and SMTP are configured from the web only** (Admin → Config).
  `.env` keeps what starts the stack: `DGX_WEB`, `DGX_API` and the generated
  infrastructure secrets. The LDAP service account and the alert recipient are
  now set in the panel too, and secrets are write-only there (typed, never
  shown back, clearable). An existing deployment's `LDAP_*`, `OIDC_*`, `SMTP_*`
  and `ADMIN_EMAIL` values are imported into the database once, at the first
  start of this version; afterwards `.env` is never read for them and the lines
  can be removed. `ADMIN_URL` is gone (the e-mail button points at
  `DGX_WEB/admin`). The host monitor reads the SMTP settings through the portal
  and keeps a root-only copy for the day the portal is down.

- **No deployment-specific name or value left in the repository.** Two
  variables are now required in `.env`, and `docker compose` refuses to start
  without them (it used to fall back to hard-coded domains): `DGX_WEB` and
  `DGX_API`. Everything else — LDAP, SSO, SMTP, the security contact — is set
  in **Admin → Config**.
- **Admin → Config now actually applies.** The panel stored its values, but
  LDAP, the SSO client and e-mail kept reading the `.env` copy loaded at
  startup. They now read the live setting (panel, then `.env`, then default)
  on every use, background threads included; the SSO client is rebuilt when
  its settings change. The panel no longer reports a configured SMTP password
  as « absent » (it looked for `SMTP_PASS` instead of `SMTP_PASSWORD`).
- LiteLLM's own SSO settings (`GENERIC_*`, `AUTHENTIK_LITELLM_*`) are gone:
  they only served its admin UI, which is disabled.
- **systemd units renamed to `dgx-*`** (backup, monitor, logs,
  docker/web/ocr restrict, traefik boot; earlyoom drop-in `dgx.conf`).
  `install.sh` installs the new names, including `dgx-logs` and
  `dgx-validation`, which existed only on the host until now.
- **Prometheus metrics renamed to `dgx_*`**: update scrape queries.
- The instance name is the Admin → Branding setting everywhere (sidebar,
  login, Support assistant, e-mails, Discord, exports, shared pages); the code
  default is « DGX ». Memory exports are tagged `dgx-memory`.

### Fixed

- Admin → Système → identity no longer starts on « DGX »: saving the card
  silently renamed the instance back to the default.
- The overview's « active sessions » counted revoked ones too; it now counts
  live sessions, and shows the people signed in.
- The group quota of a directory account was held back by ANY grant row,
  expired or not (an ISO date compared with a number).
- Quotas were labelled « per day » while they are per period (7 days by
  default): the Users table and groups now show the real period.

- The Admin and Users pages are server-rendered too: the dashboard, audit log, platform snapshot and account list come with the HTML, `?tab=` opens the right tab directly, and a non-admin gets the « reserved » page at once instead of after a 403 round-trip.
- Pages are server-rendered with their data: a full load shows the filled page at first paint (150-240 ms, no client data request) instead of an empty page filled one round-trip later; identity, branding, palette and language come with the HTML (no default flashing first). The playground's long-standing hydration error (#418) is fixed — `border-beam` resolved « auto » differently on the server — and the page sweep now fails on any hydration error.
- Page changes are 3-5x faster (≈400-750 ms → 110-290 ms until the page's data is in): the group-wide `loading.tsx` (the home skeleton, shown on every page and costing React's 300 ms fallback throttle) is gone, visited pages are reused for 30 s (`staleTimes`), media pages read the new light `/api/running-models` instead of `/api/home`, the home page no longer fetches `/api/home` twice, the ComfyUI probe refreshes in the background, and the model search no longer debounces its first query.
- Opening the portal while logged out no longer shows the empty home page for a second: the frontend proxy redirects to `/login` server-side (no session cookie, or `/api/session` answers 401).
- CI: the secret scan no longer rejects `.env.example` as a forbidden file, and `run-tests.sh` works in a clone without `.env` (placeholder `DGX_WEB`/`DGX_API` for the image build only).
- The API URL shown to users read `…/v1/v1` (compose appended `/v1` to a value
  that already ended with it).
- HTML preview errors never reached the playground (sent and listened for under two different message names).
- `/.well-known/security.txt` had expired on 2026-08-29; it is now generated by
  the portal from `DGX_SECURITY_CONTACT` (or `ADMIN_EMAIL`), always current.
- `dgx-validation.path` watched the whole `runtime/validation/` directory, so
  every manual validation run also started a second, concurrent one.
- The IPv6 mirror of the DOCKER-USER rules sat after `[Install]` in the host
  unit, where systemd ignores it: the rules did not survive a reboot.
- The LiteLLM log rotation never fired: compose interpolated `$size` to an
  empty string (now `$$size`; applies at the next LiteLLM recreate).

### Changed

- **The frontend giants are broken up** (« regarde s'il y a des choses trop
  compliquées dans le code, simplifie-le »). The playground page goes from 4195
  to 2316 lines, SettingsDialog from 1179 to 526, UsersSection from 959 to 626
  — each keeps its data layer, every section becomes its own component:
  `PlaygroundComposer`, `ThreadMessage`, `DocumentPanel`, the dialogs, the
  settings sections, the user dialogs. Verified in a real browser: message sent
  and streamed back, reasoning block expandable, settings panel and history
  intact (303 tokens · 27.2 tok/s · TTFT 2.27 s).

### Added

- Admin rework: the identity card moved to Configuration and the duplicate
  « Notification emails » card left Système; Admin → Utilisateurs no longer
  repeats the account table of the Users page (it keeps the quota policy and a
  link); the account detail gained media usage and model requests (what the
  removed « search a user » card showed); the status column is a dot and a
  word; the platform status shows free memory and the directory accounts to
  check; « add a model » is a guided dialog with per-engine examples.

- Admin → Config reworked: one card per service (LDAP, SSO, e-mail, Discord,
  security) with its state (active / incomplete / off) and a « Tester » button
  that checks the saved values — LDAP binds with the service account and counts
  the accounts, SSO reads the provider's metadata, e-mail sends the test
  message, Discord posts on the webhook. Short labels with help and examples,
  the redirect URIs to declare at the provider (copyable), and save/cancel per
  card, enabled only when something changed.

- Discord (admin-alert webhook, announcement bot, account linking) is set from
  Admin → Config too; the `.env` import now remembers each key it considered,
  so keys added to the panel later still get their one import. The owner can
  be a directory (SSO/LDAP) account: it stays an admin whatever its directory
  groups say, and the other admins cannot purge it, revoke its sessions or
  change its budget.

- **Owner account on first start.** A fresh instance has no account: the login
  page creates the owner, a local admin the other admins cannot delete, demote,
  disable or block. It requires the setup token printed in the portal's log
  (`docker logs dgx-portal 2>&1 | grep setup`), single-use, and is offered only
  while nothing administers the instance.

- LDAP and SSO groups come down into the portal's groups: LDAP `memberOf`
  and the SSO token's `groups` claim at each login, and the LDAP groups also
  between logins (with the background directory read, removals included). A
  group is one row whatever brought it — the same name in LDAP, in SSO or as a
  local group is merged — and shows its sources and member count. Its admin
  right and quota apply to its directory members (the most generous quota
  wins); a budget an admin set by hand, or a running grant, is never
  overwritten. Groups can now be edited in place.

- Admin → Users → account detail shows the account's 6-month token activity
  (totals, active days, daily heatmap), the same view as its own « Mon compte ».
- LDAP/SSO accounts show their state in the directory (active, disabled there,
  or absent) in the Users list and detail. The directory is read in the
  background (Authentik's LDAP bind alone costs ~3 s) and an unreachable
  directory never marks anyone absent.

- **The API speed is measured and shown** (« un indicateur de vitesse »):
  `latency.py` keeps a rolling window of `/api` and `/admin` request durations
  in memory (no database write per request), and the home page shows the
  median, the p95 and the sample count. The p95 tells you WHERE to look before
  anyone complains: it read 943 ms on the first cold `/api/home` of the day.

### Changed

- **The admin page is segmented into five tabs** (« la page admin devient un
  fourre-tout… propose moi quelque chose »): Vue d'ensemble / Modèles /
  Utilisateurs / Demandes / Système. `admin/page.tsx` goes from 1340 lines to
  297 — the shell keeps the data layer (one 8 s poll, the SSE log stream, the
  single in-flight lock and one confirm dialog), each section moves to
  `admin/_components/`. One action = one tab; the default tab shows state, not
  forms. Deep link `?tab=models` (unknown id falls back to the overview).
- **The model `qwen38-flash-next` now serves
  `ukisai/Swift-1.5-Qwen3.8-Flash-Next-GGUF` in IQ3_XS** (87 GB, 3 shards +
  the BF16 projector), with the SAME engine arguments as before. Verified with
  a real generation.

### Added

- **The maintenance switch moved to the overview** (« je veux ça sur vue
  d'ensemble »): it is a STATE of the platform and the one thing an operator
  reaches for when something is wrong — not a configuration form. The verbose
  introduction of the live-activity card is gone too; the numbers speak.
- **A signpost for pending decisions**: when models or budgets wait, the
  overview says how many and points to the Demandes tab — the action stays
  there (one action = one tab), but a pending approval is never discovered by
  accident.
- **« Activité en direct »** in the admin overview: sessions / memory /
  throughput + who uses the model — the state an admin had to open the home
  page to see. Missing data shows « — », never a 0 that means « I don't know ».
- **A catalog filter** (name + identifier, case-insensitive) on the Modèles
  tab, and **fold + copy** on the log block (`copierTexte`, which works over
  plain HTTP unlike the CodeBlock's clipboard button).

### Changed

- **The home page shows the capability view only** (« enleve ça… et mets juste
  le modèle si il est actif »). The « Modèles disponibles maintenant » block is
  gone entirely; each capability card now carries THE MODEL NAME when that
  capability is up — `Chat · qwen38-27b · En ligne`, `Musique · à la demande`.
  A card naming a stopped service read as « it works »; name above, state below
  tells the whole story in one glance. A minimal error card keeps a failed
  load visible (it used to be inside the removed block).
- **Every code comment is in English** (« passe tous les commentaires en
  anglais »): 166 comments across 59 files, ~401 lines — Python docstrings, TS
  doc comments, shell comments, from `dgx-portal/` to `scripts/`. Comments
  only: the diff was verified to move no literal string, msgid, identifier or
  path (the UI stays French-first by design, English lives in `lib/i18n.tsx`).
  The French that remains is quoted VERBATIM text produced by the system or
  said by a user (UI labels, server messages, model outputs) — 157 lines, all
  inside quotation marks.

## [0.2.0] - 2026-10-06

A full penetration test of the platform (three parallel audits: auth and
access control, injection and unsafe input handling, SSRF / exposure /
secrets), with the fixes. No critical finding; two HIGH, both on the media
path, both closed.

### Security

- **HIGH — ComfyUI was reachable by every container on the docker bridge,
  without any authentication.** The relay installed earlier today exposed the
  engine (which executes workflow graphs as the runner user and holds the HF
  token in its home) to `litellm` — internet-exposed — postgres and the agents.
  The firewall now accepts 8188 from the PORTAL's address only, verified live:
  `litellm → 8188` is refused. The relay unit is the repository one again
  (`BindsTo`/`PartOf` the on-demand sidecar, not enabled at boot — the
  installed copy dragged ComfyUI (33 GB) in at every boot).
- **HIGH — the relay unit had drifted** from the repository copy and was
  `enabled`: at every boot it started the relay AND ComfyUI, keeping the above
  surface up 24/7. Reinstalled and disabled.
- `/internal/authcheck` (Traefik's forwardAuth) now only answers to the proxy
  network and loopback: the 200/503 difference was a KEY-VALIDITY oracle for
  any peer sharing a network with the portal (the OCR sidecar runs third-party
  model code on one).
- The directory is now a DEMOTION CEILING for the admin role: removing an
  LDAP/SSO account from `cn=<groupe-admin>` takes the rights away immediately
  instead of leaving the session admin for up to 12 h. It can only take away,
  never grant — a directory outage must not invent an admin.
- `_client_ip` takes the LAST `X-Forwarded-For` element (the one appended by
  our trusted hop), not the first, which was client-controlled: a caller could
  rotate a fake prefix to obtain a fresh lockout key on every attempt.
- The HTML preview now sends `default-src 'none'`: a generated page could make
  the viewer's browser fetch arbitrary URLs (blind browser-side SSRF).
- The math renderer no longer crashes on crafted markers: a literal
  `\uE000<n>\uE001` in model output (prompt-injectable through the web/OCR
  tools) threw twice and broke the whole conversation — persisted, so it
  re-crashed on every reload. Marker indices are bounds-checked and the two
  private-use characters are stripped from input.
- The Markdown export escapes HTML: `</details><img onerror=…>` in a reasoning
  block became live markup when the file was opened in a permissive viewer.
- Account purge no longer resets OTHER accounts' brute-force counters: `_` is a
  LIKE wildcard and `john_` used to delete the rows of `johnX` (escaped now).
- The video download no longer splices a ComfyUI-controlled filename into
  `Content-Disposition` (quote/CRLF injection).
- `npm audit`: 0 vulnerability (the `sharp` and `source-map-js` advisories are
  gone from the shipped frontend).

### Known, for the operator

Two secrets need ROTATION (the values are not repeated here): the Authentik
→ LiteLLM OAuth client secret appears verbatim in a public commit message, and
the SMTP mailbox identity sits in tracked files and the git history. Also open,
at the infrastructure level: the `/metrics` direct-to-origin bypass (an
IP allowlist on the Traefik routers), the IPv6 counterpart of the
DOCKER-USER allowlists, and `litellm` still running as root on the shared
bridge. None is reachable from the internet today.

## [0.1.18] - 2026-10-06

The playground generates videos, reads documents, and makes 4K images — with
one generation frame per image, like the Image page.

### Added

- **The playground can now generate videos and read documents** (« le playground
  peut générer une vidéo ou appeler de l'OCR si on lui demande ? »). Two new
  tools in the image tool's exact shape: `generer_video` (ComfyUI, MiniMax H3 —
  the same entry point as the Video page) and `lire_document` (Unlimited-OCR, on
  the attached file — the same extraction as the OCR page). Both arm on an
  EXPLICIT request, start their sidecar at first use behind a memory guard, and
  report `video_service_off` / `document_service_off` with the free memory when
  the service cannot start. 28 new tests.

### Fixed

- **`generer_image` answered « je ne peux pas générer » on the operator's exact
  request** (« généré en 4K 4 images pour halloween »). Two gaps in the
  detection: past participles (« généré », « créée ») matched nothing, and
  « 4 images » is not « une image » (a numeral is not an article) — the tool was
  never armed. Both forms accepted. The tool also gained `nombre` (1–4) and
  `output_width`/`output_height`: the Image page has always upscaled to
  **3840 px** (the 4K), the tool clamped at 1536 and generated ONE image.
  Measured after: « Voici tes 4 images Halloween en 4K ! » with 4 images shown.
- **ComfyUI was unreachable from the portal.** The engine deliberately listens
  on `127.0.0.1:8188` (no auth, not network-reachable) while the container probes
  `172.19.0.1:8188` — and the `comfyui-relay.service` its own unit describes did
  not exist. Created: socat bridging the docker gateway to the engine. Before
  it, every video request died with « le service a démarré mais ne répond pas
  encore ».

### Changed

- **One generation placeholder per image**, not one: four grey frames while four
  images cook, exactly like the Image page. A single square read as « nothing is
  happening ». Same for video (16/9 frame, FilmIcon).

## [0.1.17] - 2026-10-06

Four sessions of 262 144, an honest memory budget, and the session count
displayed for vLLM.

### Changed

- **`qwen38-27b` runs 4 sessions of 262 144, with an honest memory budget**
  (« je ne vois pas le nombre de session dispo et il me reste 9 Gio de RAM, je
  veux 4 sessions de 256k »). `--max-num-seqs 4` + `--max-model-len 262144`
  were set, and `--gpu-memory-utilization` dropped **0.85 → 0.4**: vLLM
  PRE-ALLOCATES that budget, so 0.85 held ~103 GiB for a real need of ~40 —
  that is where the 9 GiB went. Measured after the change: **60 GiB free**,
  sessions 0 / 4, context 262 144.

### Fixed

- **The session count is displayed for vLLM too.** It was fed by llama.cpp's
  `/slots`, which vLLM does not publish: the line silently disappeared exactly
  when the reader wanted to know how many sessions were free. The engine
  counters (`vllm:num_requests_running` + the catalog's `--max-num-seqs`) now
  feed it — « 0 / 4 » on the home page, and the detailed line no longer hides
  when the engine is idle (a blank panel looked broken).

## [0.1.16] - 2026-10-06

A new model target — the one chosen by the operator — with speculative
decoding and vision, on an updated vLLM.

### Added

- **`qwen38-27b` — `orcarouter/Qwen3.8-27B-Uncensored-NVFP4`, served with the
  DFlash 2 drafter and VISION** (« pour le paramètre je veux qu'il prenne les
  images »). The target is the Uncensored 27B in NVFP4 (CutlassNvFp4 GEMM
  verified in the engine log), the draft is `z-lab/Qwen3.8-27B-DFlash2`
  (block-diffusion speculative decoding — its 48 CUDA graphs are captured at
  load), and `--limit-mm-per-prompt {"image":8,"video":2}` declares the vision
  the platform already knows how to use. Verified live: text answers in 0.8 s,
  and a real image is read correctly (« Quelle est la couleur dominante ? » →
  « Rouge »). The previously downloaded `Qwen/Qwen3.8-27B` (55.6 GB) was
  **deleted** — the wrong target.

### Changed

- **vLLM 0.24.0 → 0.31.0** (the default binary). DFlash support is in it
  (`@register_speculator("dflash")`), and the GB10 is properly recognised
  (sm_121).

### Fixed

- **FlashInfer's version gate no longer kills vLLM.** Its kernels live in a
  companion package (`flashinfer-cubin`) whose version trails the Python one
  (0.6.13 vs 0.7.0.post1 — there is no 0.7 cubin on PyPI): the check runs at
  IMPORT and aborted the engine outright. Aligning the packages is a trap —
  `flashinfer-python==0.6.13` drags **torch back to 2.10** and breaks vLLM
  entirely (measured). The runner now injects
  `FLASHINFER_DISABLE_VERSION_CHECK=1` into the model's environment (its spawn
  uses a minimal env, so a systemd variable never reached the process).

## [0.1.15] - 2026-10-06

The Skills tab shows every skill there is — the thirteen defaults included.

### Fixed

- **Settings → Skills now lists EVERY skill, defaults included** (« je veux
  que dans les settings quand l'onglet Compétence on voit les skills que il y a
  et meme par default »). The tab only showed the *server* skills (the
  assistant's `use_skill`) — the playground's, and above all the thirteen
  built-ins, were invisible: the empty state even claimed « Aucune compétence
  pour l'instant ». A « Playground skills (the « / » menu) » group now lists
  them all with their `/alias`, name and description — built-ins and the
  user's own — above the assistant's own group, which is now labelled as such.

## [0.1.14] - 2026-10-06

Five default skills — the operator's anti-AI SKILL.md verbatim, and four more
in the spirit of the public Claude skills.

### Added

- **Five default skills**, in the spirit of the public Claude skills and the
  one the operator supplied:
  - **anti-ia-detection** (`/anti-ia`) — the operator's SKILL.md, verbatim: spot
    and fix the tells of AI-generated French writing (25 patterns in 5 groups —
    content, vocabulary, style, chatbot artefacts — plus the part that matters
    as much as removing the tics: *adding a voice*). Built on
    Wikipedia:Signs of AI writing, adapted to French.
  - **email** (`/email`) — a professional email: sharp subject, useful body,
    right tone; two lengths, no hollow formulas.
  - **web-design** (`/webdesign`) — a complete, accessible, responsive page in
    a single HTML file (the playground already writes pages, it now designs
    them).
  - **slides** (`/slides`) — a deck where every slide asserts something, with
    the story first.
  - **meeting** (`/meeting`) — raw notes into decisions, open points, and an
    action table (what, who, when). Blanks become « à préciser », never a guess.

### Changed

- **The system prompt cap is 16 000 characters, not 4 000** — a skill's whole
  instructions live there (the anti-AI one alone is ~8 500), and cutting them
  in half silently produced half a skill. ~4 000 tokens against a 262k window;
  the bound stays as a guard against a runaway persona, not as a size budget.

## [0.1.13] - 2026-10-06

Three more essentials — two of them work without any key and fill real holes.

### Added

- **Three more essentials: Hugging Face, Exa, Discord** (« tu n'en a pas
  d'autre que tu pense essentiel ? »). Two of them work **without any key** and
  fill real holes:
  - **huggingface** (`huggingface.co/mcp`) — model and dataset search on the
    Hub: the very source of the platform's model catalog. « Which model for X »
    is now answered from the Hub, live.
  - **exa** (`mcp.exa.ai/mcp`) — web search + page reading: the one thing the
    assistant could not do at all, look *outside* the documentation (new
    releases, known incidents, announcements). Verified with real calls on
    both.
  - **discord** (waiting for its key, like the previous eight) — the platform
    already notifies a Discord channel for model and budget requests.

### Changed

- **`MAX_MCP_SERVERS` 10 → 16** — disabled servers cost the model nothing
  (their tools are never discovered), the cap only bounds the registry, and
  16 leaves room for an account's own additions on top of the pack.

## [0.1.12] - 2026-10-05

The MCP pack grows to the usual suspects — registered disabled, each waiting
for its own key before coming alive.

### Added

- **The usual MCP pack, disabled until its key arrives** (« rajoute plus de
  chose genre github gmail et plus… juste ne les active pas tant que les user
  n'ont pas set les api key »). Eight servers join the two that work straight
  away — **github**, **sentry**, **cloudflare**, **slack**, **notion**,
  **linear**, **figma**, **stripe** — all verified live (they answer 401, i.e.
  they exist and wait for a token). Each is registered **disabled**, with the
  token format it expects spelled out; **writing the key in Settings → MCP is
  what switches the server on**, so an incomplete configuration never becomes
  active by accident. Three tests lock that rule. Gmail has no public remote
  MCP endpoint (checked: no such host, aggregators redirect to their own auth)
  — see the README for the two ways around it.

### Changed

- **`scripts/mcp-essentials.sh`** is now the single source of truth for the
  pack (enabled-while-keyless / waiting-for-a-key families), and the
  per-account cap stays at 10 servers.

## [0.1.11] - 2026-10-05

The Support assistant now answers integration questions from CURRENT
documentation: two essential MCP servers, registered per account.

### Added

- **Essential MCP servers, registered per account** (« conf des mcp de base
  que tu pense essentiel »). Two, chosen for what the Support assistant
  actually lacks: **context7** (current library/framework docs — so « how do I
  integrate X » is answered from documentation, not training data) and
  **deepwiki** (Q&A over GitHub repositories). Public endpoints, no key,
  validated with the platform's own SSRF check. `scripts/mcp-essentials.sh`
  registers them for any account, so a rebuilt database or a new user does not
  quietly lose them. Verified live: the assistant calls them, and the
  third-party-output guardrail still applies to what they return.

## [0.1.10] - 2026-10-05

The Support starts clean on every visit, and its whole interface is now covered
by an automated check (19 controls against the real page).

### Changed

- **Support — it starts clear, every time** (« je veux arriver sur support et
  que la conv soit clear »). The page used to reload the last thread behind
  the reader's back; now arriving = a blank conversation, always. The previous
  thread is still kept server-side and offered behind a discreet « Reprendre »
  card — losing a whole conversation to an accidental reload would be the
  opposite defect — but it never imposes itself.

## [0.1.9] - 2026-10-05

Completes 0.1.8's log reading: LiteLLM's logs are covered too, so `read_logs`
spans every service the platform runs on the GPU side plus its gateway.

### Added

- **Support — LiteLLM's logs join `read_logs`** (« toutes les logs de tous les
  services »). The gateway now writes to the shared volume
  (`/run/dgx/litellm.log`, rotated once past 20 MB) instead of stdout only:
  the portal mounts it read-only and reads it **directly** — no runner
  involved, and above all no runner restart, which would kill the served
  model. The wrapper keeps the graceful shutdown (`sh` is PID 1 and would
  swallow SIGTERM, so the signal is trapped and forwarded). Verified live: the
  tool returns the real gateway traffic, and the assistant summarises it.
  Logs covered: model, litellm, ocr, video, voice, asr, image, music.

## [0.1.8] - 2026-10-05

The Support reads the services' logs the right way: pulled on demand through a
tool, never stuffed into the prompt.

### Added

- **Support — it reads the services' logs on demand** (« qu'il puisse appeler
  une sorte de MCP ou autre, pas que dans le system prompt »). A `read_logs`
  tool (admin-only, read-only) pulls the tail of whatever service matters —
  model runner, ocr, video, voice, asr, image, music — through the runner,
  which is the only process holding the scoped docker/journalctl rights. The
  blind 12-line log tail that used to be injected on every troubleshooting
  question is **gone from the system prompt**: the model now reads what it
  needs, once, and answers from the exact cause written there. 3 new tests,
  including one that pins the logs' ABSENCE from the context.

## [0.1.7] - 2026-10-05

The Support closes the gap between « it diagnoses » and « it repairs »: it now
sees every service's real state, and can relaunch a stopped one.

### Added

- **Support — it sees the platform's services, and can relaunch one** (« je
  suis chaud que il puisse regarder si tout fonctionne et que si un service est
  stop il puisse relancer »). Every service (ocr, video, voice, asr, image,
  music) is now listed in the assistant's context with its real state —
  `running` when it actually answers, `starting` while it loads, `stopped`,
  `failed` — read from the runner, never guessed. A new **`manage_service`**
  tool starts, restarts or stops one: admin-only, guarded by the same
  in-chat confirmation as launching a model, and it answers with the service's
  NEW state so the assistant can report « relancé, il démarre » instead of
  hoping. The unified-memory guard runs before any start (a sidecar that
  overflows takes the chat model with it). 8 new tests.

## [0.1.6] - 2026-10-05

Four additions that complete the Support's job — diagnosing — and bring it to
parity with the playground: attachments, export, dictation, and a thinking that
outlives the page.

### Added

- **Support — attachments.** A log, a config, a snippet to review: the composer
  takes text files (same 96 Ko ceiling and same named-code-block transport as
  the playground) and the drawer shows what goes out. Diagnosis from a pasted
  error was already possible; diagnosis from the *file* now is too. Text only —
  the running model has no guaranteed vision.
- **Support — export the thread.** One click keeps the whole exchange as .md:
  questions, answers, **and the thinking that led to them** (folded block, with
  its duration). What someone reporting a problem sends along with the report.
- **Support — dictation.** The composer's microphone, same Whisper sidecar as
  the playground: say what is wrong instead of typing it. Sending a message
  ends the dictation and goes out with what was transcribed.
- **Support — the thinking survives a reload.** It was streamed and displayed,
  then lost with the page: the thread now keeps it, so a reloaded conversation
  still opens the diagnosis instead of only its conclusion.

### Changed

- **Export shared** — `convAsMarkdown` & friends move to `lib/export.ts`, used
  by both chats; the reasoning is exported there too.

## [0.1.5] - 2026-10-05

Follow-up to 0.1.4, seen as soon as the new Support rendering met a real
reloaded thread: two defects in the very feature 0.1.4 introduced.

### Fixed

- **Support — the name above an answer is the model that WROTE it** (« dès que
  je refresh j'ai cette conv : qwen38-flash-next … »). The line introduced in
  0.1.4 read the *currently running* model, so a reloaded thread attributed old
  answers to whatever model runs today — and the welcome message, which is the
  UI's greeting and not an answer at all, carried a model name too. Each
  message now travels with its own model (kept in the server-side thread), and
  the name only appears when it is actually known.
- **Support — a reloaded thread opens at its end.** It greeted the reader with
  the scroll button already showing (« Scroll to bottom », untranslated at
  that). The page now scrolls to the last word on load, and uses the same
  « Descendre » stick-to-bottom mechanism as the playground.

## [0.1.4] - 2026-10-05

The Support assistant now reads exactly like the playground — same visual
registers, and its **thinking is visible** instead of being generated and thrown
away.

### Changed

- **Support — the playground's visual registers.** The question keeps its
  bubble (65 % of the column), the answer is plain text with the model named
  above it — the same three registers as the playground and the reference
  screenshots. One codebase, one look.
- **Support — the thinking is shown** (« appliquer … le thinking sur le
  support si tu pense que c'est utile » — it is). The Support already runs an
  adaptive reasoning pass, so the tokens were **generated and billed** and the
  relay dropped them: nothing let the operator see what the assistant weighed
  before answering. The reasoning is now streamed as `reasoning_content` (the
  playground's contract) and rendered in the same collapsible block — open
  while it runs — clock ticking, « Thinking… for 12 s » — then folded on the
  first answer word with its measured duration (« thought for 20 s », verified
  live). The handover is explicit: the moment the thinking starts, the block
  replaces the waiting spinner, so the reasoning → writing boundary is visible
  there too. The stray `think` tags some models leak
  *into their answer text* stay hidden: those are text, not a structured
  reasoning. `ReasoningBlock` moved to the shared components, and two backend
  tests lock both halves of that contract.

## [0.1.3] - 2026-10-05

Two things shipped together: the platform stack moves forward, and a reported
playground defect — « les questions ne marchent plus » — is fixed at its two
roots and re-verified on the whole playground.

### Fixed

- **Playground — the clarifying questionnaire works again** (« les questions ne
  marchent plus »). Two defects chained, both found on the very output that was
  reported. First, the model sometimes fails its `ask` block — an empty
  `{"questions": []}` envelope closed at once, then the real questions
  scattered through the text as separate `{"question": …}` objects, with JSON
  debris around them — and `parseAsk` gave up on the first empty block, so the
  questions came out as raw text with nothing to click. It now harvests every
  question-shaped object wherever it lands, each one parsed on its own through
  the repair chain: the reported message yields its 5 questions (the half-written
  one is skipped, a real file that happens to contain question objects stays a
  file). Second, the auto-resume (« reprends au caractère suivant ») mistook the
  stray ` ``` ` marker of that same broken block for an unfinished *file* and
  relaunched the model — which **rewrote** its questionnaire, the two attempts
  interleaving into the garbled text that was reported. A message carrying
  questions is never resumed now. Locked by 5 new parser tests, the reported
  content verbatim included.

### Changed

- **Web stack** — LiteLLM `1.102.1 → 1.104.0`, PostgreSQL `15.18 → 15.19`
  (both re-pinned by digest in `docker-compose.yml`; Postgres stays on major 15
  on purpose — the `postgres_data` volume holds the cluster, a major bump is a
  dump/restore). Verified on the running platform, not just the startup:
  the `dgx_inflight` callback is still **dispatched** on 1.104.0 — the
  synchronous hooks remain the ones LiteLLM calls (`log_pre_api_call` at
  `litellm_logging.py:1446`, `log_success_event` at `:3144`, and
  `async_log_pre_api_call` still has **zero** call site), a real request opens
  then closes its `inflight` row in `runtime/inflight.db`, its SpendLogs row lands
  (152 273 → 152 274 rows, schema only gained columns), and the whole chain
  answers through the UI (5 tokens, TTFT 1.57 s). The compose comment now makes
  that callback check part of the update procedure: a silently unwired callback
  is invisible — table created, table empty, no error.

## [0.1.2] - 2026-10-04

Same-day follow-up to `0.1.1`, which had been tagged and pushed before these
fixes: re-releasing a published tag would rewrite history, so the corrections
ship as `0.1.2`. What `0.1.1` announced did not actually work — and each item
below is measured against the live playground, not read from the code.

### Fixed

- **Playground — the chat scrolls again** (« quand un fichier est ouvert sur le
  côté la scrollbar ne marche pas »). Root cause: `ChatLayout` was given a
  `scrollRef` that was never attached to any element, and that alone turns off
  its self-scrolling (`isSelfScrolling = !scrollRef`) and renders its root with
  `overflow: visible` — the chat column then had **no scroll container at all**
  (measured: `scrollHeight` 1278 for `clientHeight` 817, `scrollTop` frozen at
  0, the wheel changed nothing). The root is now the scroll container, and the
  stick-to-bottom hook is its callback ref: the wheel, the scrollbar, the
  auto-follow and the « Descendre » button all work, and scrolling up is no
  longer yanked back down.
- **Playground — the file panel is a single scroll container again.** The
  `CodeBlock` shrank to the panel height (both of its levels are `flex: 0 1
  auto` items, `min-height` resolving to 0 behind a non-visible `overflow`) and
  its *own* inner container became the only scroller (measured: panel body
  792/792, inner code box 5 716/720) — so the auto-follow and « Descendre »,
  both wired to the panel body, did nothing. `flexShrink: 0` on the block
  restores the body as the one place that scrolls (measured after: body
  3 408/792, inner box 3 336/3 336).
- **Playground — the reasoning box is visible.** `0.1.1` styled it with
  `--color-background-subtle` and `--radius-md`: **neither token exists** in
  Astryx 0.1.8, so the declarations were dropped and the « panel » had no fill
  and no radius (measured from `getComputedStyle`: transparent background, 0 px
  radius). Real tokens now (`--color-background-muted`, `--radius-container`),
  and every token used by the app is validated against the theme — two silent
  `radius` losses on the OCR page were found the same way.
- **Playground — the settings panel remembers your choices** (« quand je
  choisis le raisonnement à toujours ou à jamais, il n'enregistre pas, je dois
  le sélectionner à chaque fois »). Nothing was persisted: every page load — and
  every round trip through another page — reset the panel to its defaults, so
  the reasoning mode (Auto / Toujours / Jamais) was re-picked each session
  (measured: `Always` selected, reload, back to `Auto`). The panel now restores
  from the browser on mount and saves on every change, per browser like the
  pinned conversations and the snippets. The system prompt a *skill* injects is
  deliberately not saved as your persona — it belongs to the skill.
- **Playground — the side panel stays while a text is written** (« quand un
  texte est lancé je veux garder la barre latérale, là il la fait
  disparaître »). Writing a *document* showed only a card in the chat: the panel
  opened on the explicit click alone, so through the whole write there was
  either no panel or the previous file's. A document write now opens the panel
  on its first word, exactly like a code file, and the finished document stays
  there. Closing it by hand is still respected (nothing reopens behind the
  user); on a phone, where there is no panel, the text streams into the chat
  instead of hiding behind the card.

### Changed

- **Playground — the thinking → writing boundary is now explicit.** While the
  model thinks, the reasoning line carries a pulsing dot and a running clock
  (« Réflexion en cours… depuis 12 s »); on the first answer word the clock
  stops on the measured duration and the block folds itself (« pensé 7 s »),
  while the answer fades in — one short transition, no guessing where the
  thinking ended. The model name now sits above the assistant's content, as in
  the reference screenshots.

## [0.1.1] - 2026-10-04

Six weeks of production use after `0.1.0`, driven almost entirely by what the
playground users asked for out loud: « ça ne ressemble pas à LM Studio », « on ne
se rend pas bien compte de la fin de réflexion », « la scrollbar ne marche pas ».
The playground gets its three visual registers, the reasoning phase gets a
visible boundary, and the side panel scrolls again.

### Added

- **Playground — LM Studio visual registers** — the user question keeps its
  bubble (capped at 65 % of the column), the reasoning lives in its own
  collapsible panel (subtle fill, hairline border, rounded — header
  « Réflexion » with the measured « pensé N s » duration), and the answer is
  plain text on the page (the bubble's `ghost` variant). Question, thought and
  answer are now told apart at a glance.
- **Playground — the thinking phase ends visibly** — the reasoning panel is
  controlled: it opens while the model thinks and folds itself on the first
  answer text. That fold *is* the reasoning→writing boundary; the duration
  stays one click away.
- **Thinking is adaptive** — the reasoning effort follows what the user
  actually asks for (« active le en fonction de ce que les user demandent »)
  instead of a fixed setting.
- **Runner — an `exllamav3` engine (TabbyAPI)** serves EXL3 models, with the
  same launch/stop ownership as llama.cpp and vLLM.
- **Runner — `Prism`, a binary for ternary GGUF** (Ternary-Bonsai-2-27B).
- **ASR sidecar is on-demand** — the transcription service loads lazily like
  the other media backends, and the portal reports an honest empty state until
  an admin or the first user starts it.
- **Dashboard — live decode rate and prefill gauge** for engines that expose no
  `/metrics` (derived from their own logs), plus a precise live gauge and a
  single error-notice identity. The ASR reaper now runs at startup.
- **Admin** — deleting a model also erases its files from disk; freed space is
  shown in MiB below 1 GiB.
- **Chat** — the system prompt carries the current date and time.

### Changed

- **Security** — responses now carry a `Permissions-Policy` header (the last
  P1 of the 2026-10-01 scan; the remaining P2/P3 findings — the last 504, the
  ratio bug, docs and permissions — are closed too).
- **HTTP** — user-facing 502s are served as 503, because Cloudflare replaces
  502 bodies with its own HTML and the client never saw ours.
- **Audit** — the rows `log_audit` evicts are archived instead of dropped.
- **Web stack** — SearXNG 2026.8.22 → 2026.10.2, crawl4ai 0.9.2 → 0.9.4.
- **Dependencies** — the two vulnerable `brace-expansion` releases are fixed;
  Dependabot's automatic PRs are paused (its alerts are kept); the dependency
  audit no longer reddens the run; the lockfile is reviewable by line.
- **Codebase** — the French comments and docstrings of the portal, the frontend
  and the services are translated to English (the PR template too), so the code
  reads in one language.
- **CI** — the gate runs the frontend unit tests, and generates the Next.js
  types before type-checking.

### Fixed

- **Playground — scrolling** — « il me ramène en bas quoi que je fasse »: the
  follow-the-bottom listener was mounted at page mount, before `ChatLayout`
  exists (it only renders on the first conversation), so it was never attached
  and the pin dragged the view to the bottom on every render. It now rides the
  `useStickToBottom` hook already used elsewhere.
- **Playground — the side panel scrollbar** — the scroll ref dug through the
  DOM for the first `overflow: auto` element and therefore attached to
  `CodeBlock`'s *inner* container (the `maxHeight` one), leaving the real
  scroll container unwatched: no live follow of the file being written, no
  « Descendre » button. `CodeBlock` no longer nests inside a scrollable
  container (its own docs warn against it) and the panel body is the single
  scroll container, for code as for documents.
- **Playground — clarifying questions** — the clickable questionnaire now
  survives MiMo's unfenced form, and the JSON-fenced form is recognised at
  all; mismatched brackets in question blocks are repaired.
- **Playground — file continuations** — a continuation no longer loses the
  file's ending, and a turn that only names a file no longer shows the
  previous half-file as a deliverable.
- **Playground — images** — images are attached when the selected model can
  actually read them, and a blocked canvas no longer yields all-black images.
- **Playground — a stopped image service is said out loud** instead of letting
  the model deny it.
- **ASR** — a failed model load is retryable (« relance la dictée » becomes
  real).
- **Health** — a failed `/v1/models` probe keeps the last known model list, and
  the dashboard derives its figures from `SpendLogs` when `/metrics` is absent.
- **Tests** — the flake motifs are frozen, the uncovered user zones are
  covered, and the gate's intermittent failure is root-caused and fixed; one
  blocking lint warning is silenced with its reason.
- **Install** — the bootstrap survives a host without `needrestart`, and the
  clone error message is actionable.

## [0.1.0] - 2026-10-01

First tagged release. The platform has been in production on a single DGX Spark
since July 2026; this tag freezes the state that the README and the screenshots
describe, and starts the version line.

### Added

- **Portal (`dgx-portal/`, Flask + Gunicorn)** — one internal service behind the
  frontend: session and API-key management, token budgets, model lifecycle,
  conversation history, memory graph, media jobs, web search, ranking, users and
  admin. Shared SQLite state, 4 workers × 16 threads.
- **Frontend (`dgx-portal-frontend/`, Next.js 16 + Astryx Design)** — the
  user-facing application: `/playground`, `/support`, `/memory`, `/ocr`,
  `/voice`, `/video`, `/image`, `/music`, `/search`, `/request`, `/ranking`,
  `/admin`, `/users`, dark and light themes, French-first UI with an English
  translation, and a `proxy.ts` that forwards to Flask while adding a per-request
  nonce CSP.
- **Playground** — streaming chat through LiteLLM, reasoning trace, self-hosted
  dictation (no browser speech API), web search with page extraction, document
  panel, image generation, pinned and shared conversations (`/c/<token>`).
- **Support assistant (`/support`)** — a tool-using assistant that can create an
  API key, request budget or request a model. The three sensitive tools do not
  execute inside the chat loop: they park a single-use, account-bound, 10-minute
  confirmation token that only the UI button can spend.
- **Memory** — a subject/relation/object graph the assistant keeps per account,
  on by default, with a recursive traversal in the UI and Markdown import.
- **Media pages** — OCR, voice cloning, video (MiniMax H3), image (FLUX.2 Klein)
  and music generation, each backed by an **on-demand** sidecar that the admin or
  the first user starts; the portal reports an honest empty state when its
  backend is not loaded.
- **Authentication** — local accounts (hashed), LDAP, and OIDC SSO, all three
  cumulative per account; optional WebAuthn/passkey second factor for local and
  LDAP accounts; server-revocable sessions with IP and user agent; a persistent
  lockout shared by every password check.
- **Budgets** — the blocking envelope is a LiteLLM user object shared by all of an
  account's keys, so the quota applies whatever client the key is used from.
  Models are priced at 1 per token, which is what makes the spend counter read as
  tokens. Per-user overrides, per-group defaults, time-limited boosts.
- **Model lifecycle** — `vllm-runner`, a host systemd daemon that owns
  launch/stop for llama.cpp, vLLM and ds4 engines; a strict argument allowlist;
  one start log per attempt; auto-resume of the last model on boot; and an
  `auto-model` LiteLLM alias that always points at whatever is currently served,
  so clients configure their endpoint once.
- **Operations** — `install.sh` bootstrap, systemd units for the runner and the
  network restrictions, a monitoring timer with email alerts, encrypted-free but
  verified SQLite backups, and `scripts/pre-push-check.sh` (test suite + i18n
  coverage + secret scan) wired as the pre-push hook.
- **Screenshots pipeline** — `scripts/screenshots.py` captures the published
  gallery in the dark theme, in English, with a dedicated non-admin `demo`
  account, blurs anything sensitive before capture and re-reads every final PNG
  by OCR to prove that no email, API key or other account's name made it in.

### Fixed

Deployment-path audit of 2026-10-01 (fresh-install rehearsal, read-only on the live
box). Every item below was invisible on the running installation, whose state had
been repaired by hand; each one broke a *clone*, a *nightly job* or a *restore*.

- **`install.sh` deployed 4 of the 13 systemd units**, no media wrapper and not a
  single sudoers rule: on a fresh install the admin could launch a model but no
  media sidecar (`command not allowed`), and the `web_net`/`ocr` network isolation
  the README describes was simply absent. It now installs every unit (monitor and
  backup via their timers), the 7 `/usr/local/sbin` wrappers, the 4 scoped sudoers
  files (validated with `visudo -c`), and grants `vllmrunner` the traversal ACL it
  needs on `/root` — without it the unit could not even open `runner.py` and
  `Restart=always` looped in silence.
- **The orphan purge could not delete anything** (`monitoring/backup.py`): the unit
  runs without `CAP_DAC_OVERRIDE` over a `0700` volume, and `os.path.isdir()`
  swallowed the `EACCES`, so it reported *0 deleted* every night while videos of
  10–100 MB accumulated. It now runs inside the portal container, which owns the
  files, and prints failures instead of hiding them.
- **The `portal.db` integrity probe was dead in silence** (`monitoring/monitor.py`):
  it returned *db unreadable* **and** `up=True`, so the exact failure it exists to
  catch (a silent reset, as on 2026-09-04) would no longer alert. Counters are read
  inside the container.
- **A fresh install handed every account a 0.002-token budget**: `docker-compose.yml`
  still overrode `KEY_MAX_BUDGET`/`KEY_BUDGET_DURATION` with the values of the first
  test account, defeating the code default of 200 M tokens/week.
- **Web search was broken on a fresh install**: SearXNG's `settings.yml` is not
  versioned (it holds a generated secret), so the image wrote its own — *without*
  the `json` format the portal requires (403 otherwise). `setup.sh` now generates it
  from `searxng/settings.yml.example`, and the template also fixes a latent YAML bug:
  two `server:` blocks in one document do not merge, so `image_proxy: true` was
  silently dropped by the second one.
- **The crawl4ai service token was created by nothing**: the missing bind mount
  became a *directory* in place of the token and the service refused to listen
  outside loopback. `setup.sh` generates it (0644 — the container is unprivileged
  and cannot read a root-owned 0600 file).
- **`dgx-portal/run-tests.sh` failed outside a directory named `ai-platform`**, so
  the command the README documents did not work on a fresh clone. The compose
  project name is now pinned, as the CI already did.
- **Deployed artifacts had drifted from the repository**: two recreate wrappers
  (a lost `--cap-drop ALL`/`no-new-privileges`, a lost image digest), a sudoers file
  that only existed on the machine, and a needrestart policy stored where a
  `cp systemd/*` would have made it inert. All four are now tracked, installed by
  `install.sh`, and identical on disk.
- **README corrections**: the public API path (`http://dgx.lan:4001` answers
  nothing — LiteLLM publishes no host port), `install.sh`'s scope, the
  `litellm/config.yaml` description, the repository tree, three modules missing from
  the backend map, and the `app.py` line count.
- **Log rotation was half-applied**: `searxng` and `crawl4ai` had been left out of
  the change that gave every other service a 20 MB × 5 cap; both were recreated.

### Security

- Hardened containers (`cap_drop: ALL`, `no-new-privileges`, non-root portal),
  digest-pinned images, restricted Docker networks, and host firewall rules that
  keep the model runner, LiteLLM and ComfyUI off the LAN.
- The portal's route inventory is locked by a test: a new route without an
  explicit guard fails the suite.
- Session state is re-read on every guarded request, CSRF tokens are compared in
  constant time, and account offboarding revokes sessions, API keys and the
  LiteLLM envelope.
- Full security audit of 2026-10-01 (code, services, network exposure,
  dependencies, sidecars): findings, fixes and the items left to the operator are
  recorded in `SECURITY.md` §3.4.

[Unreleased]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.2.0...HEAD
[0.2.0]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.18...v0.2.0
[0.1.18]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.17...v0.1.18
[0.1.17]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.16...v0.1.17
[0.1.16]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.15...v0.1.16
[0.1.15]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.14...v0.1.15
[0.1.14]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.13...v0.1.14
[0.1.13]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.12...v0.1.13
[0.1.12]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.11...v0.1.12
[0.1.11]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.10...v0.1.11
[0.1.10]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.9...v0.1.10
[0.1.9]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.8...v0.1.9
[0.1.8]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.7...v0.1.8
[0.1.7]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.6...v0.1.7
[0.1.6]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.5...v0.1.6
[0.1.5]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.4...v0.1.5
[0.1.4]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.3...v0.1.4
[0.1.3]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.2...v0.1.3
[0.1.2]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.1...v0.1.2
[0.1.1]: https://github.com/Sunderrrr/dgx-spark-llm-platform/compare/v0.1.0...v0.1.1
[0.1.0]: https://github.com/Sunderrrr/dgx-spark-llm-platform/releases/tag/v0.1.0
