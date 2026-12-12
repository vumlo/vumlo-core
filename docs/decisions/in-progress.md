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
  Built: PR 1a, `access` decides by abilities (`Ability`, `AbilitySet`, the locked sets); behaviour unchanged, proved
  by the golden table `crates/server/tests/access_golden.rs`.
  Built: PR 1b-1, the catalog (crate and schema `roles`, the built-in roles with fixed ids, migration 0063) and the
  unit roles on it (`org.unit_roles.role_id`, the switches as abilities of the role, `org.unit_grants` read from the
  catalog, migration 0064 converting what an institution had stored); the API still speaks the six switch names.
  Built: PR 1b-2, the course roles on the catalog (`teaching.memberships.role_id`, `teaching.effective_members` with
  the role's id and class, migration 0065); readers that mean students or teachers ask the class, the API still
  shows `teacher | assistant | student`.
  Built: PR 1b-3, the institution roles on the catalog (`auth.users.kind`, `auth.user_roles`, the view `auth.accounts`
  with the person's abilities, `auth.people` with `kind` and `abilities`, migration 0066 converting `users.role`);
  the `Actor` is built from the kind and the abilities, `access::stored` is gone, and the `role` the API shows is
  derived (`access::role_of`, `roles::ids::of_role`).
  Built: PR 2a-1, the institution roles leave the API and the screens (`common::Role` is gone): a person is `kind` and
  `roles` (ids), `GET /me` adds `can` and `console`, `GET /roles?level=` is the catalog, the console gate is "holds a
  console ability", the last full administrator and CLI recovery go by the `full_admin` id, migration 0067 (the account
  view lists its columns and the role ids; old audit rows say `{kind, roles}`); the web app and the console decide by
  `kind`, `can` and `console`. Plugins and modules still say `access::ContractRole` until PR 4. Design:
  `docs/superpowers/specs/2026-12-12-roles-pr-2-administration-design.md`.
  Missing: the course roles (2a-2) and the unit roles (2a-3) in the API, then administration roles, several roles per
  person, assignment by units and the roles editor (2b to 2d), modules and plugins (PR 4).
