# Decisions: in progress

Accepted and partly built. Each line says what exists and what is missing, judged from the code and
`ARCHITECTURE.md`. Built parts are not repeated in [done.md](done.md).

- ADR-0026 — Lessons made of steps, with self-check questions. Built: the question model, used by `quiz` (0050). Missing: the `lesson` item with steps.
- ADR-0101 — Roles as data. A catalog of roles (crate and schema `roles`, below `auth`) with abilities on three
  levels (institution, unit, course); assignments stay with the owner of the context (`auth.user_roles`,
  `org.unit_roles`, `teaching.memberships`); a person's kind (`student | staff`) caps what they may hold;
  `access::authorize` decides by abilities, never by role names; only `full_admin` changes roles; modules and plugins
  declare abilities (plugin `api = "3"`); stage Б (an institution creates its own roles) is planned on the same model.
  Amends 0004, 0017, 0066, 0078, 0082, 0094, 0095. Spec: `docs/superpowers/specs/2026-12-11-roles-design.md`.
  Built: PR 1a, `access` decides by abilities (`Ability`, `AbilitySet`, the locked sets, `access::stored` for today's
  stored roles); behaviour unchanged, proved by the golden table `crates/server/tests/access_golden.rs`.
  Missing: the catalog in the database (PR 1b), administration roles and several roles per person (PR 2), the API and
  the web app (PR 3), modules and plugins (PR 4).
