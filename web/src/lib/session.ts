"use client";

import { api, isDesktop } from "./api/client";
import { clearQueries, invalidate, useMutation, useQuery } from "./query";
import type { components } from "./api/schema";

export type User = components["schemas"]["User"];
/** `GET /me`: the person and what counts for them in this session (ADR-0101). */
export type Me = components["schemas"]["Me"];

/** The signed-in person, or an ApiError 401 when nobody is signed in. */
export function useMe() {
  return useQuery<Me>("/me", () => api.get<Me>("/me"));
}

/**
 * What a screen asks of a person instead of a role name (ADR-0101): what they are, and what counts for
 * them in this session. Hiding a link is a courtesy; the server decides what anyone may do.
 */
export const isStudent = (me: Pick<User, "kind">) => me.kind === "student";
/** May the person see every course of the institution (an administrator in the app)? */
export const seesEveryCourse = (me: Pick<Me, "can">) => me.can.includes("courses.view_all");
export const mayCreateCourses = (me: Pick<Me, "can">) => me.can.includes("courses.create");

export function useLogin() {
  return useMutation(async (email: string, password: string) => {
    const user = await api.post<User>("/auth/login", { email, password, client: isDesktop() ? "app" : "web" });
    clearQueries();
    return user;
  });
}

export function useLogout() {
  return useMutation(async () => {
    await api.post("/auth/logout");
    clearQueries();
    return true as const;
  });
}

export function useChangePassword() {
  return useMutation(async (current_password: string, new_password: string) => {
    await api.post("/me/password", { current_password, new_password });
    temporary = "";
    invalidate("/me");
    return true as const;
  });
}

let temporary = "";

/** Kept in memory only, so the page that asks for a new password can reuse what was just typed. */
export function rememberTemporaryPassword(password: string) {
  temporary = password;
}

export function temporaryPassword() {
  return temporary;
}

/** Where a person lands after signing in: the page they asked for, or their home (which sends whoever sees every course to the list). */
export function landingPath(user: Pick<User, "must_change_password">, next: string | null) {
  const target = next && next.startsWith("/") && !next.startsWith("//") ? next : "/";
  return user.must_change_password ? `/change-password?next=${encodeURIComponent(target)}` : target;
}

export function fullName(u: Pick<User, "name" | "surname">) {
  return `${u.name} ${u.surname}`;
}
