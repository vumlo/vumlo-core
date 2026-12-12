-- ADR-0101. The unit roles move onto the role catalog (0063): `org.unit_roles` points at a role of the
-- catalog, and the switches an administrator gave each role become the abilities of that role. What
-- is stored now is converted, so an institution that changed what a manager may do keeps exactly that.

DROP VIEW org.unit_grants;

-- The role of a person on a unit is a role of the catalog, and of the level `unit`: the pair is a
-- foreign key, so the database refuses a unit role that names a role of another level.
ALTER TABLE org.unit_roles
    ADD COLUMN role_id    uuid,
    ADD COLUMN role_level text NOT NULL DEFAULT 'unit' CHECK (role_level = 'unit');

UPDATE org.unit_roles
SET role_id = CASE role
    WHEN 'manager' THEN '019b0000-0000-7000-8000-000000000201'::uuid
    WHEN 'viewer'  THEN '019b0000-0000-7000-8000-000000000202'::uuid
END;

ALTER TABLE org.unit_roles
    ALTER COLUMN role_id SET NOT NULL,
    ADD CONSTRAINT unit_roles_role_fkey FOREIGN KEY (role_id, role_level) REFERENCES roles.roles (id, level),
    DROP COLUMN role;

-- Every role on a unit gives the baseline, to see the unit and its courses. The catalog stores it
-- with the rest, so whoever reads a role's abilities adds nothing of their own. Then the abilities of
-- each switch that is on, as `access` gives them (`UnitAbility::abilities`): UNION keeps an ability
-- that two switches share (`progress.manage`) once.
INSERT INTO roles.role_abilities (role_id, ability)
SELECT role.id, baseline.ability
FROM (VALUES ('019b0000-0000-7000-8000-000000000201'::uuid),
             ('019b0000-0000-7000-8000-000000000202'::uuid)) AS role (id)
CROSS JOIN unnest(ARRAY['units.view', 'course.view']) AS baseline (ability)
UNION
SELECT role.id, switch.ability
FROM org.unit_role_abilities stored
JOIN (VALUES ('manager', '019b0000-0000-7000-8000-000000000201'::uuid),
             ('viewer',  '019b0000-0000-7000-8000-000000000202'::uuid)) AS role (key, id)
    ON role.key = stored.role
JOIN (VALUES ('view_grades',    'grades.view'),
             ('edit_content',   'content.edit'),
             ('edit_content',   'progress.manage'),
             ('grade',          'grades.manage'),
             ('grade',          'final_grades.manage'),
             ('manage_roster',  'roster.manage'),
             ('manage_roster',  'roster.manage_staff'),
             ('manage_roster',  'course.link_groups'),
             ('manage_courses', 'course.publish'),
             ('manage_courses', 'course.edit'),
             ('manage_courses', 'progress.manage'),
             ('manage_courses', 'units.manage_courses'),
             ('manage_units',   'units.manage')) AS switch (name, ability)
    ON switch.name = stored.ability;

DROP TABLE org.unit_role_abilities;

-- One row per person and per unit their roles cover; `abilities` is the union over every covering
-- role, as the names of the catalog (`grades.view`, not `view_grades`). A role always holds its
-- baseline, so the array is never empty.
CREATE VIEW org.unit_grants AS
SELECT held.user_id,
       subtree.unit_id,
       coalesce(array_agg(DISTINCT given.ability) FILTER (WHERE given.ability IS NOT NULL),
                '{}'::text[]) AS abilities
FROM org.unit_roles held
JOIN org.unit_subtree subtree ON subtree.root_id = held.unit_id
LEFT JOIN roles.role_abilities_of given ON given.role_id = held.role_id
GROUP BY held.user_id, subtree.unit_id;
