"use client";

import { api } from "../client";
import { useQuery } from "../../query";
import type { CatalogRole, RoleLevel, RoleList } from "../types";

/**
 * The roles of the catalog (ADR-0101): what the role ids a person, a unit or a member holds are. Any
 * signed-in person may read it. `level` narrows it to the institution, the units or the courses.
 */
export function useRoles(level?: RoleLevel) {
  const key = `/roles${level ? `?level=${level}` : ""}`;
  return useQuery<CatalogRole[]>(key, async () => (await api.get<RoleList>(key)).items);
}
