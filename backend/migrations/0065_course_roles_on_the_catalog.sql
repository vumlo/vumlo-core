-- ADR-0101. The course roles move onto the role catalog (0063): `teaching.memberships` points at a role
-- of the catalog, and the roster view says which role a person holds and what class it is (`learner`
-- or `staff`) instead of its name. What is stored now is converted: the three roles keep their meaning
-- through the fixed ids of the built-in roles.

DROP VIEW teaching.effective_members;

-- The role of a person on a course is a role of the catalog, and of the level `course`: the pair is a
-- foreign key, so the database refuses a membership that names a role of another level.
ALTER TABLE teaching.memberships
    ADD COLUMN role_id    uuid,
    ADD COLUMN role_level text NOT NULL DEFAULT 'course' CHECK (role_level = 'course');

UPDATE teaching.memberships
SET role_id = CASE role
    WHEN 'teacher'   THEN '019b0000-0000-7000-8000-000000000301'::uuid
    WHEN 'assistant' THEN '019b0000-0000-7000-8000-000000000302'::uuid
    WHEN 'student'   THEN '019b0000-0000-7000-8000-000000000303'::uuid
END;

ALTER TABLE teaching.memberships
    ALTER COLUMN role_id SET NOT NULL,
    ADD CONSTRAINT memberships_role_fkey FOREIGN KEY (role_id, role_level) REFERENCES roles.roles (id, level),
    DROP COLUMN role;

-- Who is on the roster of a course (ADR-0033, ADR-0037), as the layers above read it: the people with a
-- direct membership, and the students a linked group brings. Their place there depends on the class
-- of the role, not on its name: a learner is on the roster only while active, and the group gives the
-- role of the learner of the catalog (the student). `identity.users` was renamed `auth.users` (0032).
CREATE VIEW teaching.effective_members (course_id, user_id, role_id, class, source) AS
    SELECT m.course_id, m.user_id, m.role_id, r.class, 'direct'::text
    FROM teaching.memberships m
    JOIN roles.role_list r ON r.id = m.role_id
    JOIN auth.users u ON u.id = m.user_id
    WHERE r.class <> 'learner' OR u.status = 'active'
  UNION ALL
    SELECT g.course_id, g.user_id, s.id, s.class, 'group'::text
    FROM teaching.group_roster g
    JOIN roles.role_list s ON s.id = '019b0000-0000-7000-8000-000000000303'
    JOIN auth.users u ON u.id = g.user_id AND u.status = 'active' AND u.role = 'student'
    WHERE NOT EXISTS (SELECT 1 FROM teaching.memberships m
                      WHERE m.course_id = g.course_id AND m.user_id = g.user_id)
      AND NOT EXISTS (SELECT 1 FROM teaching.course_exclusions e
                      WHERE e.course_id = g.course_id AND e.user_id = g.user_id);
