-- ADR-0101. The role catalog: one table of roles on three levels, and the abilities each holds. This
-- migration only adds; the unit roles move onto it in 0064, the course roles in 0065 and the
-- institution roles in 0066.
--
-- The abilities are text and carry no CHECK: a module adds its own (`mod.thing`) and a reader ignores
-- a name it does not know. The built-in roles have fixed ids, the constants of `roles::ids`.

CREATE SCHEMA roles;

CREATE TABLE roles.roles (
    id     uuid PRIMARY KEY,
    level  text NOT NULL CHECK (level IN ('institution', 'unit', 'course')),
    -- A built-in role has a key (its name is translated); a role of the institution's own has a name.
    key    text,
    name   text,
    -- A locked role is never changed or deleted by an administrator.
    locked boolean NOT NULL,
    -- What a course role is: someone who learns or someone who teaches. Only course roles have one.
    class  text CHECK (class IN ('learner', 'staff')),
    CHECK ((level = 'course') = (class IS NOT NULL)),
    CHECK (key IS NOT NULL OR name IS NOT NULL),
    UNIQUE (level, key),
    -- What a table of another schema points at to be sure of the level of the role it holds.
    UNIQUE (id, level)
);

CREATE TABLE roles.role_abilities (
    role_id uuid NOT NULL REFERENCES roles.roles (id) ON DELETE CASCADE,
    ability text NOT NULL,
    PRIMARY KEY (role_id, ability)
);

-- What the layers above read (CLAUDE.md section 4): the abilities of a role, with its level and class.
CREATE VIEW roles.role_abilities_of AS
SELECT a.role_id, r.level, r.class, a.ability
FROM roles.role_abilities a
JOIN roles.roles r ON r.id = a.role_id;

-- The roles with what a query needs to tell them apart, and nothing else.
CREATE VIEW roles.role_list AS
SELECT id, level, key, class
FROM roles.roles;

INSERT INTO roles.roles (id, level, key, locked, class) VALUES
    ('019b0000-0000-7000-8000-000000000101', 'institution', 'full_admin', true,  NULL),
    ('019b0000-0000-7000-8000-000000000102', 'institution', 'teacher',    false, NULL),
    ('019b0000-0000-7000-8000-000000000201', 'unit',        'manager',    false, NULL),
    ('019b0000-0000-7000-8000-000000000202', 'unit',        'viewer',     false, NULL),
    ('019b0000-0000-7000-8000-000000000301', 'course',      'teacher',    true,  'staff'),
    ('019b0000-0000-7000-8000-000000000302', 'course',      'assistant',  true,  'staff'),
    ('019b0000-0000-7000-8000-000000000303', 'course',      'student',    true,  'learner');

-- The full administrator: every ability but learning (an administrator is on no roster).
INSERT INTO roles.role_abilities (role_id, ability)
SELECT '019b0000-0000-7000-8000-000000000101', ability
FROM unnest(ARRAY[
    'people.manage', 'settings.view', 'app_downloads.manage', 'reports.view', 'terms.manage',
    'groups.view', 'groups.manage', 'plugins.view', 'plugins.manage', 'mail.view', 'mail.manage',
    'roles.define', 'courses.view_all', 'courses.create',
    'units.view', 'units.manage', 'units.manage_courses',
    'course.view', 'course.edit', 'course.publish', 'course.delete', 'course.link_groups',
    'roster.manage', 'roster.manage_staff', 'content.edit', 'grades.manage', 'grades.view',
    'final_grades.manage', 'progress.manage'
]) AS ability;

-- The teacher of the institution: may create courses.
INSERT INTO roles.role_abilities (role_id, ability) VALUES
    ('019b0000-0000-7000-8000-000000000102', 'courses.create');

-- The roles on a course. The assistant is the teacher without the four abilities the teacher adds.
INSERT INTO roles.role_abilities (role_id, ability)
SELECT role_id, ability
FROM (VALUES ('019b0000-0000-7000-8000-000000000302'::uuid), ('019b0000-0000-7000-8000-000000000301'::uuid)) AS roles (role_id)
CROSS JOIN unnest(ARRAY[
    'course.view', 'course.edit', 'roster.manage', 'content.edit', 'grades.manage', 'grades.view',
    'progress.manage'
]) AS ability;

INSERT INTO roles.role_abilities (role_id, ability) VALUES
    ('019b0000-0000-7000-8000-000000000301', 'course.publish'),
    ('019b0000-0000-7000-8000-000000000301', 'course.link_groups'),
    ('019b0000-0000-7000-8000-000000000301', 'roster.manage_staff'),
    ('019b0000-0000-7000-8000-000000000301', 'final_grades.manage'),
    ('019b0000-0000-7000-8000-000000000303', 'course.learn');
