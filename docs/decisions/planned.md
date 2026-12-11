# Decisions: planned

Not built. The first group has an ADR (0055, deferred on purpose). The rest comes from the "Not in v1", "planned"
and "Open questions" parts of `ARCHITECTURE.md` and has no ADR yet; each one needs an ADR before it is built.

## Deferred on purpose
- ADR-0055 — Not built, not reserved in code: widgets, an end-user CLI (the name `vumlo-cli` belongs to the admin tool),
  native mobile clients, the module `vpl`, release binaries, down migrations.
  Third-party plugins and authenticated module routes were added later by 0066; the module `ai_agent` by 0070 (in progress).

## Accepted, not built
- ADR-0101 — Roles as data. A catalog of roles (crate and schema `roles`, below `auth`) with abilities on three
  levels (institution, unit, course); a role held at a level covers everything below it; assignments stay with the
  owner of the context (`auth.user_roles`, `org.unit_roles`, `teaching.memberships`, each with a foreign key that fixes
  the level). A person's kind (`student | staff`) replaces `auth.users.role` and caps what they may hold; a course role
  has a class (`learner | staff`) that domain queries read. `access::authorize` decides by abilities, never by role
  names. Built-in roles: `full_admin` (locked), `teacher`, `support`, `enrolment_office`, `plugins_admin`; unit
  `manager`, `viewer`; course `teacher`, `assistant`, `student` (locked). Only `full_admin` changes roles; a dean assigns
  within their own abilities. Modules and plugins declare abilities (plugin `api = "3"`); a module's abilities exist
  only while it is there; `ai_agent.roles` becomes a switch. Stage Б (an institution creates its own roles) is planned
  on the same model. Amends 0004, 0017, 0066, 0078, 0082, 0094, 0095; takes "configurable roles" from the list below.
  Spec: `docs/superpowers/specs/2026-12-11-roles-design.md`.

## No ADR yet
- What `institution.mode` should change beyond the default grading scale: terminology, dashboards.
- Guardians: an institution role linked to specific students.
- Webhook subscriptions with HMAC and retries (`ARCHITECTURE.md` lists them as planned).
- CLI login (device flow) and personal access tokens: the sessions exist in the data, no endpoints.
- Server command `import-users`; the config key `editor.html`.
- Group ownership, so a teacher can see group members without linking the group.
- Multi-tenancy, LTI 1.3, WASM plugins, realtime updates (listed as not in v1). Configurable roles: ADR-0101.
