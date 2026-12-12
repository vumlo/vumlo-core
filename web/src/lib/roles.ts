import type { CatalogRole, Kind } from "./api/types";
import { translate } from "./i18n/core";
import type { MessageKey } from "./i18n/core";

/** The built-in roles of the catalog by key, in the words of the app. A role an administrator made has a name instead. */
const BUILT_IN: Record<string, MessageKey> = {
  full_admin: "role.admin",
  teacher: "role.teacher",
  assistant: "role.assistant",
  student: "role.student",
  manager: "un.role.manager",
  viewer: "un.role.viewer",
};

/** A role of the catalog in words. */
export function roleLabel(role: Pick<CatalogRole, "key" | "name">): string {
  if (role.name) return role.name;
  const message = role.key ? BUILT_IN[role.key] : undefined;
  return message ? translate(message) : (role.key ?? "");
}

/** What a person is, in words, when they hold no role to name them: a student, or a member of staff. */
export function kindLabel(kind: Kind): string {
  return translate(kind === "student" ? "role.student" : "role.staff");
}

/**
 * A person in words: the roles they hold, by the catalog, or what they are when they hold none. The
 * catalog may not have arrived: then the kind says it.
 */
export function personLabel(person: { kind: Kind; roles: string[] }, catalog: CatalogRole[] | undefined): string {
  const held = person.roles.flatMap((id) => catalog?.filter((role) => role.id === id) ?? []);
  return held.length > 0 ? held.map(roleLabel).join(", ") : kindLabel(person.kind);
}
