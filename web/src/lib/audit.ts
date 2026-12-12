import { translate } from "./i18n/core";
import type { MessageKey } from "./i18n/core";
import type { AuditRecord, CatalogRole, Kind } from "./api/types";
import { personLabel } from "./roles";

/** The actions the server writes to the audit log (ADR-0053); each has a sentence `aud.<action>`. */
const ACTIONS = [
  "content.item.create", "content.item.delete", "content.item.publish", "content.item.reorder", "content.item.revision_publish", "content.item.update",
  "content.module.create", "content.module.delete", "content.module.publish", "content.module.reorder", "content.module.update",
  "course.archive", "course.create", "course.delete", "course.exclusion.restore", "course.group.link", "course.group.unlink", "course.member.put",
  "course.member.remove", "course.owner.transfer", "course.publish", "course.restore", "course.update",
  "grade.publish", "grade.save",
  "group.create", "group.delete", "group.member.add", "group.member.remove", "group.members.remove", "group.members.replace", "group.rename",
  "institution.mode",
  "subgroup.create", "subgroup.delete", "subgroup.member.add", "subgroup.member.remove", "subgroup.rename",
  "term.create", "term.delete", "term.update",
  "user.create", "user.disable", "user.enable", "user.password_reset", "user.rename", "user.role_change",
] as const;

type Action = (typeof ACTIONS)[number];

const known = (action: string): action is Action => (ACTIONS as readonly string[]).includes(action);

/** What the journal says a person was or became: `{kind, roles}`, the roles by catalog id (ADR-0101). */
const personOf = (value: unknown): { kind: Kind; roles: string[] } | null => {
  const v = value as { kind?: unknown; roles?: unknown } | null | undefined;
  if (!v || (v.kind !== "student" && v.kind !== "staff") || !Array.isArray(v.roles)) return null;
  return { kind: v.kind, roles: v.roles.filter((r): r is string => typeof r === "string") };
};

/**
 * One audit entry in words: who did it, what they did and a detail. The server sends the action and the
 * names (ADR-0053). `catalog` names the role ids of an account that was made or changed.
 */
export function auditLine(e: AuditRecord, catalog?: CatalogRole[]): { who: string; what: string; detail: string } {
  const who = e.actor ? `${e.actor.name} ${e.actor.surname}` : translate("au.system");
  const target = e.resource_label ?? translate("au.gone");
  const what = known(e.action) ? translate(`aud.${e.action}` as MessageKey, { target }) : `${e.action} ${target}`;
  const is = (action: string) => e.action === action;
  const to = is("user.role_change") ? personOf(e.meta.to) : is("user.create") ? personOf(e.meta) : null;
  const from = is("user.role_change") ? personOf(e.meta.from) : null;
  const detail = from && to ? `${personLabel(from, catalog)} → ${personLabel(to, catalog)}` : to ? personLabel(to, catalog) : "";
  return { who, what, detail };
}
