# Roles as data: design

Status: approved by the owner (2026-12-11), not built. ADR-0101 (`docs/decisions/planned.md`).
Origin: the brainstorm of roadmap item 7 (2026-12-11), which found that what an institution needs is not more install
questions but administration that more than one kind of person can do safely, and that this rests on roles.
Delivery: one spec, stacked PRs (section 12). Stage В is built now; stage Б is planned and the data model is ready for it.

## 1. Intent

Vumlo is meant to replace Moodle in many kinds of institution, from a school to a university, so it has to fit all of
them rather than one. In each of them several kinds of people run the system:

- **devops** installs, updates and owns the host (files, containers, secrets). Already served by `create-vumlo` and
  `vumlo-cli` (ADR-0095, ADR-0096); this design does not change their reach.
- **administrators of different reach**: a full administrator, and people who should do only part of the work: support
  staff who help people sign in, an enrolment office that keeps terms and groups, someone who runs the plugins.
- **people who run part of the institution**: a dean or a head of department, through units (ADR-0094).
- **teachers, assistants, students** in courses.
- **agents acting for one of them.** Two different things:
  - the **Buddy** (module `ai_agent`, ADR-0070) is first of all a learning assistant for students and teachers. It is
    an optional module: an institution may not have it at all;
  - **an agent of the person's own choice** (Claude Code, Claude, GPT, Gemini, ...) reached through MCP, or Claude Code
    on the host through `vumlo-cli`. For administrators this is the main way to change things without walking through
    a thousand switches ("Claude, give the enrolment office of the Faculty of Law the right to ..."). Students and
    teachers may also bring their own agent instead of the Buddy, if the institution allows it.

  Either way an agent acts as the person: it meets the same `authorize` (the Buddy already does: it adds no role check
  of its own, `ARCHITECTURE.md`) and never gets a door the person does not have. What an agent may reach is the
  institution's setting (section 7, audiences). The MCP server and personal tokens are the next design ("agents"); this
  one gives them the rules to stand on.

Today an administrator is one all-powerful role, every admin is equal (ADR-0095), and the only roles an institution can
shape are the unit roles `manager` and `viewer`. Roles are fixed in code in several places (section 3), so a new role
means changes across the backend, the plugin SDK and the web app.

The owner's decisions (the brainstorm of 2026-12-11):

1. The goal is stage **Б**: an institution composes its own roles from switches, as in Moodle, but safely.
2. Start with stage **В**: Vumlo ships the roles; the admin turns their switches on and off (as unit roles work now).
   В must be built so that Б is an extension, not a rewrite.
3. Only a full administrator defines roles (in Б: creates them; in В: changes their switches). A dean assigns roles
   inside their unit, never giving more than they hold themselves.
4. Approach 2 of section 4: one catalog of roles and abilities; assignments stay with the layer that owns the context.
5. Not too many bans is as important as not letting anyone break things: allow, with a preview, a journal and a way
   back; refuse only what cannot be fixed from the console.
6. Nobody uses Vumlo yet: break and rebuild freely where it makes the architecture clean (the standing rule). Until 1.0
   this covers the API too: the goal before 1.0 is a system that works and can grow without breaking later, and
   CLAUDE.md section 9 is amended to say so.
7. Plugins move to abilities: routes declare abilities and the identity carries kind, class and abilities
   (`api = "3"`), with the SDK and every plugin in the same delivery.
8. The `ai_agent` key `roles` goes; whether someone may use the Buddy is a switch of the module on the roles.
9. What comes with a module (its abilities, its switches, its settings) exists only while the module is there. An
   institution without AI sees no AI switch, and nothing fails because of one.

## 2. Goals, non-goals, anti-goals

Goals
- A role is data: a row in a catalog with a level and a set of abilities. Adding a role in Б needs no code.
- `access::authorize` decides by abilities, never by role names. It stays the only place that decides, and stays pure
  (no database).
- Three levels: institution, unit, course. A role held at a level covers everything below it.
- New institution roles in В: support, enrolment office, plugins administrator, next to the full administrator.
- A person may hold several institution roles.
- A session's audience may narrow what a person's abilities reach (the console rule of today, generalised), so the
  agents design can let an institution decide how far an agent goes.
- The guarantees of today hold unchanged: a student is never staff of a course, never holds unit or administration
  powers, never sees draft grades or answer keys (CLAUDE.md section 6, ADR-0037).

Non-goals (В)
- Creating, copying or deleting roles (that is Б, section 11).
- Course roles beyond teacher, assistant and student (Б).
- Guardians (planned.md), multi-tenancy.
- The MCP server, personal access tokens and the agent audience: the agents design, next after this one.
- Groups in units and lists of people. They are later designs and build on this one.
- Permissions for plugins as callers (scopes, ADR-0066). They are machine permissions, not roles of people, and stay
  as they are.

Anti-goals (a failure even if it works)
- A role name compared anywhere outside the catalog's own code: in a service, in the web app, in a plugin.
- A switch that lets a student hold staff, unit or administration powers.
- A person who can give someone more than they hold, or give themselves anything.
- An installation left without an active full administrator.
- Moodle's failure: a permission whose effect nobody can explain. Every allow must be explainable as "ability A from
  role R at context C".

## 3. What exists (facts the design builds on)

- **Decisions.** `access::authorize(actor, Action)` (`backend/crates/access/src/lib.rs`) decides 54 actions, deny by
  default. `course_can` answers the web app's course screens from the same rules (ADR-0094).
- **Institution role.** `auth.users.role`: `admin | teacher | student` (`CHECK`), one per person. `find_session`
  (`auth/src/repo.rs`) reads it with the session on every request, so a change is seen by the next request. A console
  session exists only for `role = 'admin'`. `common::Role` is the type.
- **Course role.** `teaching.memberships.role`: `teacher | assistant | student`, one per person per course; the owner
  is a teacher whose id is `teaching.courses.owner_id`. A linked group gives its students the role `student`. The view
  `teaching.effective_members (course_id, user_id, role, source)` is what every reader above uses: gradebook, final
  grades, progress, mail audiences (`students | teachers`), the plugin reads.
- **Unit roles.** `org.unit_roles (unit_id, user_id, role)` with `manager | viewer`, one per person per unit;
  `org.unit_role_abilities (role, ability)` holds the six switches (`view_grades`, `edit_content`, `grade`,
  `manage_roster`, `manage_courses`, `manage_units`), changed by an admin in the console and by `vumlo-cli roles`.
  `org.unit_grants` is the view; `access::UnitGrant` is a `u8` bitset that `teaching` puts into `CourseAccess`.
- **Rules about who may hold what.** In `access`: `CourseAccess::for_actor` (a student's teacher role, ownership and
  unit grant are ignored), `course_role_allowed` (a student may be an assistant or a student of a course, an admin
  nothing), `group_role_allowed` (only students are group members), `unit_role_allowed`, `effective_unit_grant`,
  `implicit_access` (`Via::Admin | Via::Unit`, audited). Outside `access`: `teaching` refuses a course to a student
  creator and ownership to anyone but a teacher or admin; `auth` allows the console and CLI recovery only to an admin
  (`admin_for_cli`); `auth::apply_user_update` refuses to demote or disable the last active admin
  (`lock_active_admins`); `learning::people::update_user` runs the side effects of a demotion (ADR-0082).
- **Modules.** `module_api::Permission { name, roles: &[Role] }`; `Action::Module` lets the listed institution roles
  through. The `ai_agent` module also reads `roles = "teacher,admin"` from `vumlo.toml`.
- **Plugins.** A plugin route declares `roles` and `course_roles` by name (`access::PluginRoute`, ADR-0078); the SDK
  in `vumlo-plugins` checks them again (`who.role`, `who.course_role`, `who.is_admin`); `PluginUser` carries the role.
- **API.** `role` is a field of `User` (`/me`, `/admin/users`) and of `UpdateUserRequest`; `CourseRole` appears in
  roster and card DTOs.
- **Web.** About 30 places compare a role name (`role === "teacher"`), although course screens already read `can`.

## 4. Approaches

1. **One store of assignments** ("person, role, where" for every level). Clean on paper, but the table must point at
   courses (`teaching`), units (`org`) and the institution: it either lives above `teaching`, where `auth` and `org`
   cannot read it, or keeps "where" as an id without a foreign key, so the database no longer guarantees the context
   exists. It also takes the roster away from `teaching`, which owns groups, exclusions and owners. Rejected: it
   breaks the layering it was meant to clean up.
2. **One catalog of roles and abilities; assignments stay with the owner of the context.** Institution roles in
   `auth`, unit roles in `org`, course roles in `teaching`, each pointing at the catalog. `access` receives abilities
   and knows no role names. **Chosen**: one model on all three levels from the first PR, and each layer keeps owning
   its data.
3. **In stages: institution and units first, courses later.** Like 2, with course roles left in code for a while.
   Rejected: two mechanisms at once, for a saving the owner does not want.

## 5. Vocabulary

- **Kind** of a person: `student | staff`. A property of the account (`auth.users.kind`, replacing `role`), not a role.
  It caps what a person may ever hold (section 7). It is fixed in the sense of not being a role, not immutable: an
  admin changes it through `learning::people::update_user`, which keeps the side effects of ADR-0082. Google's first
  sign-in creates a `student`, as today. `common::Role` is replaced by `common::Kind`.
- **Level**: `institution | unit | course`. Fixed in code.
- **Ability**: one named switch. The core abilities are an enum in `access` (section 6). Modules and plugins declare
  their own (section 10). An ability has a **scope**, the lowest level where it acts: an institution ability
  (`terms.manage`), a unit ability (`units.manage`) or a course ability (`grade`).
- **Role**: a row of the catalog: a level, a name, a set of abilities. A role at a level may hold abilities of that
  level and of every level below it; it acts on its context and everything under it. An institution role holding
  `grade` may grade in every course; a unit role holding it, in every course of the unit's subtree.
- **Class** of a course role: `learner | staff`. Fixed in code, carried by every course role. Domain queries ("the
  students of this course", mail audiences, the gradebook's rows, progress, final grades, the plugin reads) read the
  class; `authorize` reads abilities. Without this a custom course role in Б (for example an auditor who may not
  submit) would silently change who counts as a student. Б adds `observer` (section 11).
- **Built-in role**: a role Vumlo ships, with a stable `key` (`full_admin`, `teacher`, ...) and a translated name.
  **Locked** built-in roles cannot change their core abilities; the others can (section 8).
- **Assignment**: a person holds a role in a context. Institution: `auth.user_roles`; unit: `org.unit_roles`;
  course: `teaching.memberships`.

## 6. Abilities

`access::Ability` is the code vocabulary. Each ability declares:

- its **scope** (institution, unit, course);
- its **kind cap**: whether a `student` may ever hold it;
- **console**: whether it is administration, which counts only in a console session (ADR-0095);
- **risk tags**, shown when someone grants it: `personal_data`, `grades`, `configuration`, `plugins`, `destructive`;
- **implies**: the abilities it cannot work without (`grade` implies `submissions.view`). A role always stores the
  closed set; removing an ability that another one needs removes the dependent one too, and the preview says so;
- **full-admin only**: `roles.define` is held by `full_admin` and cannot be added to any other role;
- **learner**: a learner ability (`work.submit`, `own_results.view`) is held only by course roles of class `learner`,
  never from a unit or institution role. Today only a course's students submit; an admin does not.

`AbilitySet` is a bitset wider than today's `u8` (`u128` leaves room for Б). Module and plugin abilities are not in the
bitset; the actor carries them as a small set of names (section 10).

**How actions map to abilities.** Every `Action` needs exactly one ability, except the actions everyone signed in may
take (`ManageOwnAccount`, `ViewTerms`, `ViewOwnCourses`, `ViewEditorProfiles`, `ViewOwnUnits`), which need none. Two
actions may share an ability only when today's `authorize` answers them alike for every combination of institution
role, course role, ownership, unit abilities and audience; actions that answer alike today may still get abilities
of their own where a later role needs them apart (the console abilities below all answer "a console admin" today).
PR 1a's golden table (section 13) is the judge. The names are fixed in PR 1a, because PR 1b stores them:

| Scope | Abilities (and today's actions) |
|---|---|
| institution, console | `people.manage` (`ManageUsers`; split in PR 2), `settings.view`, `app_downloads.manage`, `reports.view`, `terms.manage`, `groups.view`, `groups.manage`, `plugins.view`, `plugins.manage`, `mail.view`, `mail.manage`, `roles.define` (`ManageUnitRoleAbilities`; full-admin only). `roles.assign` comes in PR 2 |
| institution, app | `courses.view_all` (`ViewAllCourses`), `courses.create` (`CreateCourse`) |
| unit | `units.view` (`ViewUnit`), `units.manage` (`ManageUnits`), `units.manage_courses` (`ManageUnitCourses`) |
| course, staff | `course.view` (`ViewCourse`, `ManageContent`, the staff side of `ViewContent`), `course.edit`, `course.publish` (publish, archive), `course.delete` (delete, transfer), `course.link_groups` (`LinkGroups`, `ChangeGroupLinks`), `roster.manage` (`ManageRoster`, `ChangeRoster`, membership of learners), `roster.manage_staff` (membership of staff), `content.edit`, `grades.manage` (grade, publish, gradebook settings), `grades.view` (gradebook, submissions, progress, final grades), `final_grades.manage`, `progress.manage` |
| course, learner | `course.learn` (`SubmitWork`, `MarkDone`, `ViewOwn*`, and the learner side of `ViewCourse` and `ViewContent`) |

What stays a rule rather than an ability: a learner sees a course and its content only when they are published and
released (ADR-0010); a former student's view of their old grades follows their history (`ViewFormer*`); the owner of a
course may delete it and transfer it (ownership is a fact of the course, not a role), as may whoever holds
`course.delete` or `course.transfer` from above.

**Kind caps reproduce today.** A student may hold a course ability exactly when the built-in `assistant` or `student`
role holds it today (`course_role_allowed`: a student may be an assistant). Every other course ability (the root
actions of ADR-0004: publish, archive, delete, transfer, staff membership, group links), every unit ability and every
institution ability is staff-only.

## 7. Storage, layers, resolution

**Where the catalog lives.** A new crate `roles` (schema `roles`), between `mail` and `auth`: `auth` needs the catalog
(console login, CLI recovery, the last-admin guard, the default of a first sign-in), and `auth` is the lowest layer
that has assignments. Tables:

- `roles.roles (id uuid, level text, key text NULL, name text NULL, locked bool, class text NULL)`:
  `UNIQUE (level, key)` (`teacher` is a key at the institution and at the course level), `CHECK (level IN (...))`, `CHECK ((level = 'course') = (class IS NOT NULL))`, `CHECK (key IS NOT NULL OR name IS NOT
  NULL)`, `UNIQUE (id, level)` for the foreign keys below. Built-in roles have a `key` and are named by translation;
  Б's roles have a `name`.
- `roles.role_abilities (role_id, ability text)`: core and module abilities as text (no `CHECK` can list module
  abilities). A stored ability nobody registered is ignored when resolving, not an error (as an unregistered activity
  type is read as unavailable, ADR-0097).
- Declared view `roles.role_abilities_of (role_id, level, class, ability)` for the layers above; a line in
  `architecture.rs`.

**Assignments, each with the level enforced by the database**: a constant column `role_level` with a `CHECK` and a
composite foreign key `(role_id, role_level)` onto `roles.roles (id, level)`, so a course membership can never point at
a unit role.

- `auth.user_roles (user_id, role_id, role_level = 'institution')`, primary key `(user_id, role_id)`: several per person.
- `org.unit_roles (unit_id, user_id, role_id, role_level = 'unit')`: one per person per unit, as today.
- `teaching.memberships (course_id, user_id, role_id, role_level = 'course', ...)`: one per person per course, as
  today; a linked group gives the built-in `student` role. `teaching.effective_members` exposes `role_id` and `class`
  instead of `role`; every reader that meant "students" reads `class = 'learner'`, "teachers" (today `teacher` and
  `assistant`, the mail audience of ADR-0085) reads `class = 'staff'`, and returns the same rows as today.
- `org.unit_role_abilities` is dropped: its switches become the abilities of the built-in roles `manager` and `viewer`.

**Resolution.** Each owner turns its own assignments into abilities and hands them to `access`, as `UnitGrant` does
today:

- `auth` (`find_session`, every request) loads the kind, the institution `AbilitySet` (the union of the person's
  institution roles) and their module and plugin ability names into the `Actor`. Nothing about abilities is stored on
  the session, so a change is seen by the next request, as now.
- `org.unit_grants` becomes the union of the abilities of the person's unit roles on the unit and its ancestors.
- `teaching` fills `CourseAccess` with the course role (id, class, abilities), ownership, status and the unit
  abilities for the course's unit.
- `access` combines: course role ∪ unit abilities ∪ institution abilities, after applying the kind cap as today's
  `for_actor` does: for a student, a course role holding any ability a student may not hold is ignored as a whole
  (not reduced to its allowed part), ownership is ignored, unit abilities are ignored, and institution abilities a
  student may not hold are ignored. Then it applies the console rule and the release rules. It reads no database.
- **Audiences.** A session has an audience, and an audience may narrow the abilities that count in it. `access` owns
  the rule; the session carries the audience, as today. В has two:
  - `console`: everything the person holds;
  - `app`: everything but administration, which is the institution abilities marked console, and unit abilities when
    they come from an institution role. This is today's split (ADR-0095): an admin runs units only in the console, but
    works in any course from the app (audited). Unit abilities from a unit role count in the app, as now.

  The agents design adds `agent` (a personal token, MCP): what counts in it is the institution's setting per role, so
  that, for example, a student's own agent can read and explain but not submit, as the Buddy's "coach, never author"
  rule does today. No code for it is written here.
- **Who may be on a course.** From PR 2: anyone whose kind passes the role's caps. In PR 1a and 1b, as today, a holder of
  `full_admin` is on no course (`course_role_allowed`).
- The explain query and the preview of section 9 are flows in `learning`: they read the three assignment views.

Migrations (append-only: one conversion migration for each slice of PR 1b, section 12, and the first slice also has
the one that creates the catalog and seeds the built-in roles), together: `kind` from `role` (`student` →
`student`, otherwise `staff`); `admin` → the role `full_admin`; `teacher` → the institution role `teacher`; course and
unit rows → the built-in role ids; the unit switches as stored now (not the defaults) → the abilities of `manager` and
`viewer`. Then the old columns and `org.unit_role_abilities` go.

**Built-in roles have fixed ids.** Every built-in role (all levels) is seeded with a fixed UUID that is also a constant in
the crate `roles`, so no code looks a role up by `(level, key)`: a membership write names its role by constant, and a
test checks the seeded ids and ability sets against the constants of `access`.

**Two declared views.** `roles.role_abilities_of` (one row per ability, for resolving abilities) and `roles.role_list
(id, level, key, class)` (one row per role, for the layers that need a role's class without multiplying rows).

**`Role` after `stored`.** `common::Role` stays as the value the API shows until PR 3. `access::role_of(kind,
abilities)` derives it (`admin` when the person may define roles, else by kind); it is the definition of that field, and
PR 3 deletes it with the field. `Actor::for_tests` and `for_tests_in` keep taking a `Role` in tests, through a mapping
that lives in `test_support.rs`.

## 8. Built-in roles in В

| Level | Key | Locked | Abilities (defaults) |
|---|---|---|---|
| institution | `full_admin` | yes | every ability but the learner ones, `roles.define` included |
| institution | `teacher` | no | `courses.create` |
| institution | `support` | no | `people.view`, `people.edit` (names, password reset, signing out) |
| institution | `enrolment_office` | no | `terms.manage`, `groups.view`, `groups.manage`, `people.view`, `courses.create`, `courses.view_all`, `roster.view`, `roster.manage` |
| institution | `plugins_admin` | no | `plugins.view`, `plugins.manage`, `mail.view` |
| unit | `manager` | no | today's defaults of `manager` |
| unit | `viewer` | no | today's defaults of `viewer` |
| course | `teacher` (staff) | yes | every course staff ability |
| course | `assistant` (staff) | yes | today's assistant: no root actions |
| course | `student` (learner) | yes | `work.submit`, `own_results.view` |

"Locked" covers core abilities only. Module and plugin abilities may be turned on and off on every role, locked ones
included (a module ability cannot touch a core guarantee; this is how an admin turns the Buddy on for students).

What changes on purpose (each in PR 2, after PR 1a and 1b have proved that today's rules are kept):

- A person may hold several institution roles; the console opens for anyone holding a console ability.
- `ManageUsers` is split, so support can help people without changing kinds, statuses or roles.
- A full administrator is staff and may also be on a course (today an admin can be on none): a small school's admin
  often teaches.

## 9. The safety rules

1. **Few, coarse abilities with their dependencies closed** (section 6): a role cannot come out half-working.
2. **Three levels, additive only.** No per-course overrides, no "prohibit". The answer to "why may she do this" is one
   list.
3. **Locked core roles.** Nobody changes what a student, a course teacher, an assistant or the full administrator can
   do in the core. In Б they are copied, never edited.
4. **No escalation.** A person may give or take role R at context C only when: they are not the person concerned
   (the rule of today: a grant never reaches the actor's own row); they hold `roles.assign` effective at C; every
   ability of R is in their own effective set at C after the kind mask; the person concerned may hold R by kind.
   Defining roles needs `roles.define`, which only `full_admin` holds.
5. **Preview before a role's abilities change**: how many people hold it, on how many units and courses, what each
   added or removed ability reaches, with its risk tags. A flow in `learning` reads the three assignment views.
6. **Journal and a way back.** Every change of a role's abilities and every assignment is an audit row with the
   previous and the new value. The console offers "restore the previous set" from a role-change entry.
7. **Explain.** A query (not part of `authorize`) answers "what may this person do here, and why": each ability with
   the role and the context it comes from. For support staff, for AI, and for the tests.
8. **The last full administrator.** The last active holder of `full_admin` cannot lose it, be disabled or become a
   student; the check locks the holders as `lock_active_admins` does today.
9. **Audit inside courses.** A change inside a course made with an ability that did not come from the person's own
   course role is audited (`events::audit_implicit`). This is today's rule (`Via::Admin | Via::Unit`) stated for any
   source.
10. **CLI recovery** (`vumlo-cli admin create`, `admin set-password`) stays for `full_admin` only.

## 10. Modules, plugins, AI, web, API

- **Modules** declare abilities instead of roles: `module_api::Ability { name, scope, student_allowed, risk,
  default_roles: &[built-in key] }`. `Action::Module` asks for the ability. At start, an ability seen for the first
  time is written onto its default built-in roles, once (the catalog keeps the names it has seen); after that the
  admin decides.
- **What comes with a module goes with it.** A module's abilities exist only while the module is compiled in and on:
  the roles page, the explain answer and `can` show only those; `authorize` never meets one of a module that is off,
  because its routes are not mounted. The rows of a module that was taken away stay in `roles.role_abilities` and are
  ignored, so nothing fails, and turning the module back on brings the admin's choices back. The same holds for a
  plugin's abilities when the plugin is disabled or removed (removal deletes its rows, as it deletes its other data).
- **Plugins** declare abilities on their routes instead of `roles` and `course_roles`, and the signed identity a plugin
  receives carries the kind, the course class and the abilities the route asked about. This is a new plugin contract
  (`api = "3"`); the SDK and the 13 plugins of `vumlo-plugins` move to it in the same delivery. A plugin's own abilities
  are named under its id (`<plugin>.<name>`) and come with its manifest.
- **The Buddy.** The key `roles` of `[modules.ai_agent]` goes. Who may use the Buddy is the module's ability
  (`ai_agent.use`) on the roles, switched in the console; its defaults are today's default of the key. The module's
  other settings stay where they are.
- **Agents.** Nothing new here beyond audiences (section 7): an agent acts as the person and meets the same
  `authorize`. The explain query (rule 7) and the previews are what make an agent safe to ask: it can say what a
  change would do before it is made.
- **Web.** No role names: `/me` answers the person's kind and what they may do at the institution level (as `can`), the
  course screens keep reading `course_can`, the units page reads the unit's `can`. The ~30 comparisons go.
- **API.** `User.role` and `UpdateUserRequest.role` are replaced by `kind` and `roles`; course DTOs carry the role's key
  and class instead of `CourseRole`. Replaced, not added beside: before 1.0 the API changes when the design needs it,
  with the web app, the admin console and the desktop app in the same change (CLAUDE.md section 9, amended).
- **Console.** The roles page grows from today's unit-role switches: every editable role with its abilities, risk
  tags, the preview and the way back. The people page assigns institution roles. The units page in the app assigns
  unit roles, within rule 4.
- **CLI**, the console's terminal twin: `vumlo-cli roles show|set` generalised to every editable role, and commands to
  give and take institution roles.

## 11. Stage Б (planned, not built here)

- Create a role at a level: blank, or a copy of a built-in one; delete a role nobody holds.
- Course roles beyond the built-ins, with the class `observer` added for roles that are neither learners nor staff
  (an external examiner, a guardian's view).
- Nothing in the data model changes: `roles.roles` already holds roles with a `name` and no `key`.

## 12. Delivery (stacked PRs)

1. **PR 1a, `access` decides by abilities; nothing else changes.** No migration, no SQL. `Kind`, `Ability`,
   `AbilitySet`, the locked sets as constants, `authorize` and every public rule of `access` on abilities. Course
   roles are locked until stage Б, so they stay the enum `CourseRole`, with `CourseRole::abilities()`, and
   `CourseAccess` and `Action` keep their shape. Today's stored institution roles and unit switches are read as
   abilities in one module, `access::stored`. Before any change, a golden test records today's answers of `authorize`,
   `course_can`, `implicit_access` and the other public rules for every profile (institution role, audience, course
   role, ownership, course status, unit abilities); the new code must reproduce it exactly.
2. **PR 1b, the catalog in the database, in three stacked slices.** Live data exists (UCU), so each slice has its own
   migration that converts rows and its own test that runs the migration over rows of the old shape; the golden table
   stays green after each. The API keeps `role`, computed from kind and `full_admin`, until PR 3 removes it in the
   same stack.
   - **1b-1, the catalog and the unit roles.** The crate `roles` (schema, built-in roles with fixed ids, the two
     declared views), `org.unit_roles` onto the catalog, `org.unit_role_abilities` gone, `org.unit_grants` from the
     catalog.
   - **1b-2, the course roles.** `teaching.memberships` onto the catalog, `class` in `effective_members`, and the
     queries that mean "students" or "teachers" onto the class (a query that means one specific role, such as the
     assistants, keeps naming that role).
   - **1b-3, the institution roles.** `kind` and `auth.user_roles`, the `Actor` built from the catalog,
     `access::stored` deleted.
2. **PR 2 and PR 3, merged (amended 2026-12-12).** The owner chose a clean order: `Role` leaves the API and the
   screens first, then the administration roles, in four whole slices (backend, API, web, console, desktop each):
   2a `Role` goes, 2b administration roles, 2c assigning inside units and explain, 2d what a role holds. The design
   is `docs/superpowers/specs/2026-12-12-roles-pr-2-administration-design.md`; it replaces the two items that stood
   here (PR 2: administration roles, several roles per person, the console gate by ability, the split of
   `ManageUsers`, rules 4 to 8, admins on courses; PR 3: `kind` and `roles` in the API, `can` in `/me`, the web app
   without role names, the console pages).
4. **PR 4, modules and plugins.** Module abilities, the Buddy's switch instead of `roles`, the plugin contract
   `api = "3"`; in `vumlo-plugins`, the Python SDK and every plugin, as one PR there (updated, not rewritten). Delivered
   together with the design "a plugin contract for any language" (section 16).

Docs in the PRs: the ADR line, `ARCHITECTURE.md`, CLAUDE.md sections 4 and 5 (the layer `roles`; "no role checks"
becomes "no role names outside `roles` and `access`"), `docs/decisions` (section 14).

## 13. Tests

- The golden table of PR 1a (the proof that nothing changed), kept green through PR 1b.
- PR 1b: the conversion migration run over rows of the old shape; every declared view exists after migrating; the
  seeded locked roles equal the constants of `access`, and every seeded ability name parses.
- Every CLAUDE.md section 6 test passes unchanged.
- Kind caps: an assignment over the cap is refused, and an over-cap ability that reached the resolver is masked.
- Escalation: a dean cannot give a role wider than their own, nor anything to themselves; only `full_admin` defines.
- The last full administrator.
- The level foreign keys: a course membership with a unit role is refused by the database.
- An unregistered stored ability is ignored.
- `server/tests/authorization.rs` lists every new operation.

## 14. Decisions this changes

ADR-0004 (institution and course roles), ADR-0017 ("an admin promotes teachers" becomes assigning the role
`teacher`), ADR-0037 (kept, by the kind cap), ADR-0066 (module permissions), ADR-0078 (plugin route roles), ADR-0082
(the side effects follow `kind`), ADR-0094 (its non-goal "roles other than manager and viewer"), ADR-0095 ("every admin
is equal"), planned.md ("configurable roles" moves to this ADR).

## 15. Settled by the owner (2026-12-11)

1. **The plugin contract** moves to abilities (`api = "3"`), with the SDK and all 13 plugins; no role names stay in it.
   Plugins stay separate HTTP services that may be written in any language and run beside the core; the Python SDK
   is one helper, not the way in. Nothing is rewritten in another language.
2. **The API** is replaced where the design needs it: before 1.0 the rule is a working system that can grow without
   breaking, not additive-only changes. CLAUDE.md section 9 is amended in the same branch as this design.
3. **`ai_agent.roles`** is removed; the Buddy is a switch on the roles, and it exists only with the module.

## 16. Next designs, in order

1. **Agents**: personal access tokens (planned.md), an MCP server as an optional module, the `agent` audience and what
   an institution lets agents reach per role; Claude Code on the host keeps using `vumlo-cli`.
2. **A plugin contract for any language**, delivered with PR 4: a contract document for plugin authors, a JSON Schema
   of the manifest generated from the core (as `vumlo-cli config schema` is), signing test vectors, and a check of a
   running plugin in any language (for example `vumlo-cli plugin check <url>`) built on the core's own code, so it
   cannot drift. Today the contract is written only in the ADRs, the core's Rust and inside the Python SDK.
3. **Groups in units** (reopens the ADR-0094 non-goal, agreed).
4. **Lists of people**: a list of emails creates accounts before the first sign-in; the first Google sign-in links to
   them (exists); an upload never disables anyone.
5. Then the support tools the brainstorm found missing: viewing a course as a student, undoing a deletion,
   announcements for the whole institution, actions on many courses at once.

## 17. Left to the builder

Exact ability names and their grouping (by the golden-table rule of section 6); the bitset width; the names of tables
and endpoints; the console layout of the roles page; the shape of the explain answer; the CLI command names; the
wording of the risk tags.
