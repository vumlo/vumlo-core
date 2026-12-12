-- ADR-0101. The institution roles move onto the role catalog (0063): a person has a `kind` (student or
-- staff, what they are) and holds roles in `auth.user_roles` (what they may do at the institution).
-- What is stored now is converted: an `admin` holds the full administrator, a `teacher` the teacher of
-- the institution, a `student` no role. Then the column `role` goes.

-- The kind of a person caps what they may hold (`access`): a student is a student whatever else.
ALTER TABLE auth.users ADD COLUMN kind text;
UPDATE auth.users SET kind = CASE role WHEN 'student' THEN 'student' ELSE 'staff' END;
ALTER TABLE auth.users
    ALTER COLUMN kind SET NOT NULL,
    ADD CONSTRAINT users_kind_check CHECK (kind IN ('student', 'staff'));

-- The role of a person at the institution is a role of the catalog, and of the level `institution`:
-- the pair is a foreign key, so the database refuses a role of another level. A person may hold
-- several (administration roles come with ADR-0101 PR 2).
CREATE TABLE auth.user_roles (
    user_id    uuid NOT NULL REFERENCES auth.users (id) ON DELETE CASCADE,
    role_id    uuid NOT NULL,
    role_level text NOT NULL DEFAULT 'institution' CHECK (role_level = 'institution'),
    PRIMARY KEY (user_id, role_id),
    CONSTRAINT user_roles_role_fkey FOREIGN KEY (role_id, role_level) REFERENCES roles.roles (id, level)
);
CREATE INDEX user_roles_role_id_idx ON auth.user_roles (role_id, user_id);

INSERT INTO auth.user_roles (user_id, role_id)
SELECT id, CASE role
    WHEN 'admin'   THEN '019b0000-0000-7000-8000-000000000101'::uuid
    WHEN 'teacher' THEN '019b0000-0000-7000-8000-000000000102'::uuid
END
FROM auth.users
WHERE role IN ('admin', 'teacher');

-- Nothing reads the old column any more once these two views are recreated without it.
DROP VIEW teaching.effective_members;
DROP VIEW auth.people;
ALTER TABLE auth.users DROP COLUMN role;

-- A person with the abilities their institution roles give them, as the names of the catalog. `auth`
-- reads it for every request and every list; the abilities are never stored on the person or on
-- the session, so a change of role takes effect on the next request.
CREATE VIEW auth.accounts AS
SELECT u.*,
       coalesce((SELECT array_agg(DISTINCT given.ability ORDER BY given.ability)
                 FROM auth.user_roles held
                 JOIN roles.role_abilities_of given ON given.role_id = held.role_id
                 WHERE held.user_id = u.id), '{}'::text[]) AS abilities
FROM auth.users u;

-- What the layers above read about a person (CLAUDE.md section 4): who they are, what kind, and what
-- they may do at the institution; no credentials.
CREATE VIEW auth.people AS
SELECT id, name, surname, email, kind, status, (email_verified_at IS NOT NULL) AS email_verified,
       abilities
FROM auth.accounts;

-- The roster of a course as in 0065. A student who comes from a group must be a student at the
-- institution: the kind says it now.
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
    JOIN auth.users u ON u.id = g.user_id AND u.status = 'active' AND u.kind = 'student'
    WHERE NOT EXISTS (SELECT 1 FROM teaching.memberships m
                      WHERE m.course_id = g.course_id AND m.user_id = g.user_id)
      AND NOT EXISTS (SELECT 1 FROM teaching.course_exclusions e
                      WHERE e.course_id = g.course_id AND e.user_id = g.user_id);
