# Roles PR 2: administration roles, and an API without role names (design)

Status: approach approved by the owner (2026-12-12); this document awaits approval. ADR-0101.
Builds on: `docs/superpowers/specs/2026-12-11-roles-design.md` (the roles spec, "the spec" below), whose PR 1a and
PR 1b are built (#94 to #97). This document replaces the spec's PR 2 and PR 3 (section 12) with one sequence of four
slices; the spec's section 12 is amended to point here. Everything else in the spec stands.

## 1. Intent

The spec's intent is unchanged: an institution is run by administrators of different reach (support staff who help
people sign in, an enrolment office that keeps terms and groups, someone who runs the plugins, next to the full
administrator), safely enough for a non-technical administrator, conveniently for devops, and in a way an agent can
be asked to change.

What this document adds is the order. The owner asked for it to be **clean**, read as:

- **no state in between that lies.** With several roles per person and the API still answering one `role`, a support
  person would read as `teacher`, and the console, which lets in only `role === "admin"` (`web-admin/src/components/
  ConsoleShell.tsx`), would shut them out. Code that exists only to keep such a state going (a `role_of` that guesses
  from several roles) is not written;
- **each layer changes once, into its final shape.** The API is not changed thinly now and again later;
- **each slice is whole**: backend, API, web app, console and desktop app in the same slice (CLAUDE.md section 9), so a
  slice leaves the product working as described, even if the stack is released only at its end.

## 2. Approaches

1. **PR 2 backend and CLI only, PR 3 API and web after it (the spec as written).** Smallest PR 2, but the state
   between the two is the lie above, and `role_of` must grow guesses for several roles only to be deleted in PR 3.
2. **PR 2 with a thin piece of PR 3** (`/me` with `kind`, `roles` and `can`; the console's gate and people page).
   Each slice usable, but the API changes twice.
3. **PR 2 and PR 3 merged, `Role` removed first, in whole slices.** The API reaches its final shape for people
   before a second institution role exists, so nothing has to guess; each later slice adds one kind of power with its
   backend, API and screens. **Chosen by the owner** (2026-12-12).

## 3. Goals, non-goals, anti-goals

Goals (the spec's PR 2 and PR 3, together)
- No role name in the API, the web app, the console or the desktop app. People are described by their `kind`, the
  roles they hold, and what they may do (`can`).
- The institution roles `support`, `enrolment_office`, `plugins_admin` next to `full_admin` and `teacher`; a person
  may hold several.
- The console opens for anyone who holds an administration (console) ability, and shows them only what they may use.
- `ManageUsers` is split, so support can help people without changing kinds, statuses or roles.
- A full administrator may be on a course.
- The safety rules 4 to 8 of the spec: no escalation, preview, journal and a way back, explain, the last full
  administrator.

Non-goals
- Stage Б (creating, copying or deleting roles; course roles beyond the three built-ins).
- The plugin contract and module abilities (PR 4, unchanged; see section 5, "What still names roles").
- Agents, MCP, personal tokens (the next design).
- Groups in units, lists of people (later designs).

Anti-goals (a failure even if it works)
- A role name compared anywhere outside `access` and `roles`, in Rust, TypeScript or SQL.
- Anyone gaining more than they hold through someone else's account or role: by assigning, by editing a person who
  holds more, or by editing themselves.
- An installation without an active full administrator.
- A golden-table answer that changes without being listed and argued in its PR.

## 4. Constraints

- The slices are stacked on #97 and on each other, like PR 1b. Nothing is released between them; the release that
  carries them has one set of upgrade notes (migrations 0063 onwards).
- Live data exists (UCU): every migration converts what is stored; migrations are append-only.
- The golden table (`backend/crates/server/tests/access_golden.rs`, `golden/access.txt`): slice 2a changes its inputs
  and keeps its answers byte for byte; from slice 2b an answer may change only on purpose, listed in the PR.
- CLAUDE.md section 14 in full for every slice: the Rust checks, `web/` typecheck and build, `desktop/` checks.
- No new dependency (ADR-0014).

## 5. The slices

### 2a. `Role` leaves the API and the screens (behaviour unchanged)

After 2a only two institution roles exist, as now, and nobody can do anything they could not do before. What changes
is how people are described.

- **API.** `User` (in `/me` and `/admin/users`) answers `kind` and `roles` (the institution roles the person holds:
  id, key and name) instead of `role`. `/me` also answers `can`: the institution abilities that count in this session
  (the session's audience applied), which is what the web app and the console decide by. Creating and updating a
  person take `kind` and `roles` (role ids). The list filter `role` becomes `kind` and `role_id`. Course DTOs carry the
  course role's `key` and `class` instead of `CourseRole`; the course screens keep deciding by `course_can`.
- **Web app, console, desktop.** Every comparison of a role name goes: the institution checks read `can` or `kind`,
  the course checks read `course_can` or `class`, a label is translated from the role's `key`. The console lets in
  whoever holds a console ability in `can` and shows each page by the ability it needs (today the full administrator
  holds them all, so nothing visible changes). The people page shows and edits `kind` and `roles`.
- **Backend.** `common::Role`, `access::role_of` and `roles::ids::of_role` go from the people side. `course_role_allowed`,
  `group_role_allowed` and `unit_role_allowed` take the kind and the abilities. `Actor::for_tests` takes a kind and an
  ability set; the golden test keeps its three profiles (labelled as before) as kind and abilities, and its answers file
  does not change. Assigning roles is still `ManageUsers` (full administrators only) in 2a; the rule changes in 2b.
- **What still names roles (my call).** The plugin contract `api = "2"` (a route's `roles`, the signed `X-Vumlo-Role`,
  `PluginUser.role`) and the module manifest (`module_api::Permission.roles`, used by `dummy` and `ai_agent`) are
  external or module contracts that PR 4 moves to abilities, with the SDK and the 13 plugins. Until then the role name
  is that contract's value only: the type moves out of `common` into `access` (beside `PluginRoute`), derived from kind
  and abilities in one function there, and nothing outside the plugin and module contracts uses it. From 2b this
  contract sees every staff member who may not define roles as `teacher`; that is the most it can say, a route still
  meets `authorize` in the core, and PR 4 ends it.

### 2b. The administration roles

- **Catalog.** A migration seeds `support`, `enrolment_office` and `plugins_admin` (fixed ids, not locked) with the
  spec's section 8 defaults, and adds the abilities they need: `people.view`, `people.edit`, `roles.assign`, and a
  course ability for reading a roster if `roster.manage` is too much for the enrolment office (named by the builder).
- **`ManageUsers` is split.** Seeing people (`people.view`); helping them: names, password reset, signing them out
  (`people.edit`); changing kind and status and creating people (`people.manage`); giving and taking institution roles
  (`roles.assign`). The full administrator holds all of them.
- **Who may be edited.** A password reset or a change of someone's account can become a way into that person's
  powers, so `people.edit` and `people.manage` do not reach everyone. They never reach the actor's own roles, kind
  or status. They reach a person who holds no administration (console) ability the actor lacks (the owner's
  decision, section 8): support helps every student and teacher, but not a full administrator, an enrolment office or
  a plugins administrator, so support can never climb into another administrator's powers. The accepted risk is that
  support may enter a teacher's account (and with it the grades of their courses); every reset and change is an audit
  row naming who made it.
- **Assigning institution roles** follows the spec's rule 4 at the institution: not one's own; `roles.assign` held;
  every ability of the role within the actor's own; the person's kind may hold it. Several roles per person.
- **The console** opens (sign-in and the session gate) for anyone holding a console ability, and shows the pages
  their `can` allows. CLI recovery (`vumlo-cli admin create`, `admin set-password`) stays for `full_admin` only.
- **The last full administrator** (rule 8): the last active holder of `full_admin` cannot lose it, be disabled or
  become a student, with several roles per person.
- **A full administrator may be on a course.** `course_role_allowed` lets staff of any role hold a course role. An
  action through one's own course role is not audited as implicit; one that needed an institution or unit ability is
  (rule 9). This is the first slice where golden answers change; each is listed in the PR.
- **People page** gives and takes institution roles; **CLI** gives and takes them too. Each assignment is an audit
  row with the roles before and after (rule 6, for assignments).

### 2c. Assigning inside units, and explain

- **Rule 4 at a unit.** `roles.assign` becomes an ability a unit role can carry (`UNIT_CARRIED` grows by it, on
  purpose), so a dean (a unit `manager`, once the full administrator turns it on: off by default) gives and takes unit roles inside
  their unit and its subtree, never a role wider than their own effective abilities there, never to themselves, never
  to a student. The units page in the app does it, within `can`; the CLI too.
- **Explain (rule 7).** A read that answers "what may this person do here, and why": each ability with the role and
  the context it comes from. A flow in `learning` reading the three assignment views; shown in the console's people
  page and the units page, and available to the CLI (and later to agents).

### 2d. What a role holds: switches, preview, journal and a way back

- **Every editable role** (all but the locked ones) has its switches changed by `roles.define` (full administrator
  only), in the console's roles page (grown from today's unit-role switches) and with `vumlo-cli roles show|set`
  generalised.
- **Dependencies closed** (rule 1): an ability's `implies` are added with it and removed with it, and the change says so.
- **Risk tags** shown with each ability (`personal_data`, `grades`, `configuration`, `plugins`, `destructive`).
- **Preview** (rule 5) before a change: how many people hold the role, on how many units and courses, what each added
  or removed ability reaches.
- **Journal and a way back** (rule 6): each change of a role's abilities is an audit row with the previous and the
  new set (assignments already are, from 2b); the console offers "restore the previous set" from a role-change entry.

Then **PR 4** (modules and plugins) as the spec says.

## 6. Tests

The spec's section 13, plus:
- 2a: no role name in `web/`, `web-admin/`, `desktop/` (a check in the build or a test, the builder's choice); `/me`
  answers `can` by audience; the golden answers file is byte-identical.
- 2b: each new role does what its defaults say and nothing more (a profile per role in the golden table, added in this
  slice); support cannot edit or reset someone with more abilities, nor themselves; a support person signs into the
  console and sees only their pages; the last full administrator with several roles; an administrator on a course is
  not audited as implicit when acting through their course role.
- 2c: a dean cannot give a role wider than their own, nor anything to themselves or to a student; explain names the
  role and the context of every ability it lists.
- 2d: an ability and its implied ones are added and removed together; preview counts match what the change does; a
  restore puts the previous set back and is itself journalled.

## 7. Docs

Per slice: the ADR-0101 line in `docs/decisions/in-progress.md`, `ARCHITECTURE.md`, CLAUDE.md section 5 (in 2a: the
`Role` sentence goes; what still names roles is the plugin and module contract until PR 4). In this document's
branch: the spec's section 12 points here.

## 8. Decided, and left to the builder

Decided by the owner (2026-12-12): approach 3; "clean" as section 1 reads it; `people.edit` and `people.manage`
reach anyone who holds no administration ability the actor lacks (2b), chosen over "only people with no ability beyond
the actor's" (support could not help teachers) and "everyone but full administrators" (support could climb into
another administrator's powers).

My calls, for the owner to check:
- Four slices rather than three: who holds what (2b, 2c) and what a role holds (2d) are reviewed apart.
- The plugin and module contracts keep a role name until PR 4, owned by `access` (section 5, 2a).
- `/me` `can` is the institution abilities that count in the session; course and unit decisions stay with
  `course_can` and the unit's `can`.
- Assigning roles stays `ManageUsers` in 2a and becomes `roles.assign` with rule 4 in 2b.
- `roles.assign` on the unit role `manager` is off by default (2c); the full administrator turns it on.

Left to the builder: the exact names of new abilities, endpoints and CLI commands; the shape of `roles` and `can` in
the API; the console layout; the shape of the explain answer; the wording of the risk tags; how 2a checks that no
role name is left in the screens.
