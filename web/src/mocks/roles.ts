import type { CatalogRole, Kind } from "@/lib/api/types";

/**
 * The role catalog the mock server answers with (ADR-0101): the seven built-in roles with the ids the real
 * server seeds. A mock person is a kind and the ids of the institution roles they hold, as in the API.
 */
export const FULL_ADMIN = "019b0000-0000-7000-8000-000000000101";
export const INSTITUTION_TEACHER = "019b0000-0000-7000-8000-000000000102";

export const CATALOG: CatalogRole[] = [
  { id: FULL_ADMIN, level: "institution", key: "full_admin", name: null, class: null },
  { id: INSTITUTION_TEACHER, level: "institution", key: "teacher", name: null, class: null },
  { id: "019b0000-0000-7000-8000-000000000201", level: "unit", key: "manager", name: null, class: null },
  { id: "019b0000-0000-7000-8000-000000000202", level: "unit", key: "viewer", name: null, class: null },
  { id: "019b0000-0000-7000-8000-000000000302", level: "course", key: "assistant", name: null, class: "staff" },
  { id: "019b0000-0000-7000-8000-000000000303", level: "course", key: "student", name: null, class: "learner" },
  { id: "019b0000-0000-7000-8000-000000000301", level: "course", key: "teacher", name: null, class: "staff" },
];

/** What a mock person is and holds. */
export type Standing = { kind: Kind; roles: string[] };

export const ADMIN: Standing = { kind: "staff", roles: [FULL_ADMIN] };
export const TEACHER: Standing = { kind: "staff", roles: [INSTITUTION_TEACHER] };
export const STUDENT: Standing = { kind: "student", roles: [] };

/** Does the person hold the role that runs the institution (what the server's rules call implicit ownership)? */
export const holdsFullAdmin = (person: { roles: string[] }) => person.roles.includes(FULL_ADMIN);
