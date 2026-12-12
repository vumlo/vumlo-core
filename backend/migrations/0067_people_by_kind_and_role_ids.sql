-- ADR-0101, PR 2a-1. The API describes a person by their kind and the ids of the institution roles they
-- hold, no longer by a role name. Two things follow in the database.
--
-- The account view lists its columns (0066 wrote `u.*`, which a view freezes at the time it is made, so
-- a column added to `auth.users` later would never have reached it) and adds the ids of the roles held.
-- Its first columns are unchanged, so `auth.people` keeps working as it is.
CREATE OR REPLACE VIEW auth.accounts AS
SELECT u.id, u.email, u.status, u.email_verified_at, u.must_change_password,
       u.created_at, u.updated_at, u.name, u.surname, u.kind,
       coalesce((SELECT array_agg(DISTINCT given.ability ORDER BY given.ability)
                 FROM auth.user_roles held
                 JOIN roles.role_abilities_of given ON given.role_id = held.role_id
                 WHERE held.user_id = u.id), '{}'::text[]) AS abilities,
       coalesce((SELECT array_agg(held.role_id ORDER BY held.role_id)
                 FROM auth.user_roles held
                 WHERE held.user_id = u.id), '{}'::uuid[]) AS role_ids
FROM auth.users u;

-- The journal of what was done to people said `{"role": "teacher"}`; it now says what the person is and
-- holds: `{"kind": "staff", "roles": [<id>]}`. A row written before is converted by the mapping that
-- 0066 used (admin: staff and the full administrator; teacher: staff and the teacher of the
-- institution; student: a student with no role), so the journal reads the same before and after.
CREATE FUNCTION pg_temp.audit_person(role text) RETURNS jsonb LANGUAGE sql IMMUTABLE AS $$
    SELECT jsonb_build_object(
        'kind', CASE role WHEN 'student' THEN 'student' ELSE 'staff' END,
        'roles', CASE role
            WHEN 'admin'   THEN jsonb_build_array('019b0000-0000-7000-8000-000000000101')
            WHEN 'teacher' THEN jsonb_build_array('019b0000-0000-7000-8000-000000000102')
            ELSE '[]'::jsonb END)
$$;

UPDATE events.audit_log
SET meta = (meta - 'role') || pg_temp.audit_person(meta ->> 'role')
WHERE action = 'user.create' AND meta ? 'role';

UPDATE events.audit_log
SET meta = (meta - 'from' - 'to')
           || jsonb_build_object('from', pg_temp.audit_person(meta ->> 'from'),
                                 'to',   pg_temp.audit_person(meta ->> 'to'))
WHERE action = 'user.role_change' AND meta ? 'from' AND meta ? 'to';
