# Contribuer au microservice Livraison

## Gitflow

Le dépôt suit le modèle **Gitflow**.

| Branche       | Créée depuis | Fusionnée dans      | Rôle                                         |
| ------------- | ------------ | ------------------- | -------------------------------------------- |
| `main`        | —            | —                   | Code en production. Chaque merge = une version taguée |
| `develop`     | `main`       | —                   | Intégration continue du développement        |
| `feature/*`   | `develop`    | `develop`           | Nouvelle fonctionnalité ou chantier technique |
| `release/*`   | `develop`    | `main` et `develop` | Préparation d'une version (stabilisation)    |
| `hotfix/*`    | `main`       | `main` et `develop` | Correctif urgent en production               |

Règles :

- On ne pousse **jamais** directement sur `main` ni sur `develop` : tout passe par une Pull Request.
- Une branche `feature/*` traite un seul sujet et reste courte.
- Nommage : `feature/<sujet-court>`, `release/<x.y.z>`, `hotfix/<sujet-court>`
  (ex. `feature/suivi-livraison`, `release/0.1.0`, `hotfix/statut-livraison`).
- Les versions suivent [SemVer](https://semver.org/lang/fr/) et sont taguées sur `main` (`v0.1.0`).
  La version de `Cargo.toml` est mise à jour dans la branche `release/*`.

### Exemple : nouvelle fonctionnalité

```bash
git switch develop
git pull
git switch -c feature/suivi-livraison
# ... commits ...
git push -u origin feature/suivi-livraison
# puis ouvrir une PR feature/suivi-livraison -> develop
```

## Messages de commit

Format [Conventional Commits](https://www.conventionalcommits.org/fr/) :

```
<type>(<portée optionnelle>): <description courte à l'impératif>
```

Types : `feat`, `fix`, `docs`, `chore`, `refactor`, `test`, `ci`, `build`, `perf`.

Exemples : `feat(suivi): exposer l'état d'une livraison`,
`fix: refuser la prise en charge d'une commande déjà réservée`.

## Tests

- Toute fonctionnalité arrive avec ses tests dans la même PR : tests unitaires de la logique
  métier (dans un module `#[cfg(test)] mod tests` du fichier testé) et tests d'intégration
  dans `tests/` pour les routes et les consommateurs d'événements.
- Tout correctif de bug commence par un test qui reproduit le bug.
- Une PR n'est pas prête tant que les tests ne passent pas. On ne désactive pas un test
  (`#[ignore]`) et on n'ajoute pas de `#[allow(...)]` Clippy pour faire passer la CI.

## Pull Requests

Avant d'ouvrir une PR :

```bash
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
docker compose up -d mongo rabbitmq   # nécessaires aux tests d'intégration
cargo nextest run            # ou cargo test si cargo-nextest n'est pas installé
cargo build --release
cargo audit                  # failles connues des dépendances (cargo install cargo-audit)
```

`cargo fmt --all` corrige le formatage automatiquement. Pour installer cargo-nextest :
`cargo install cargo-nextest --locked`.

La CI GitHub Actions (`.github/workflows/workflow.yml`) rejoue Clippy, le formatage et les
tests (avec une base MongoDB) et vérifie la compilation avec Rust 1.89, sur chaque push vers
`develop` ou `main` et sur chaque PR vers ces branches. Les images Docker ne sont construites
et testées que sur les PR vers `main` (job long) : après une modification du `Dockerfile` ou
de `docker-compose.yml`, les tester en local avec `docker compose up --build`.
Une PR doit décrire **quoi** et **pourquoi**, et indiquer comment la tester.
