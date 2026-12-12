import type { IconName } from "@/components/Icon";
import type { MessageKey } from "./i18n/core";
import { isStudent, type Me, seesEveryCourse } from "./session";

export type NavItem = { label: MessageKey; href: string; icon: IconName; match: (path: string) => boolean };

const starts = (prefix: string) => (path: string) => path === prefix || path.startsWith(`${prefix}/`);

const home: NavItem = { label: "nav.home", href: "/", icon: "home", match: (p) => p === "/" };
const courses: NavItem = { label: "nav.courses", href: "/courses", icon: "courses", match: (p) => starts("/courses")(p) || starts("/course")(p) };
const calendar: NavItem = { label: "nav.calendar", href: "/calendar", icon: "calendar", match: starts("/calendar") };

/** Navigation only hides links; the server decides what a role may do. */
const unitsItem: NavItem = { label: "nav.units", href: "/units", icon: "units", match: starts("/units") };

/** `units`: the person holds a role on at least one unit, whatever they are (ADR-0094). */
export function navFor(me: Pick<Me, "kind" | "can">, { units }: { units: boolean }): NavItem[] {
  const items = (): NavItem[] => {
    // Whoever sees every course (an administrator) has neither grading nor grades: administration is the console's (ADR-0095), its link is in the account menu.
    if (seesEveryCourse(me)) return [home, courses, calendar];
    if (isStudent(me)) return [home, courses, calendar, { label: "nav.grades", href: "/grades", icon: "grades", match: starts("/grades") }];
    return [home, courses, calendar, { label: "nav.grading", href: "/grading", icon: "grading", match: starts("/grading") }];
  };
  return units ? [...items(), unitsItem] : items();
}
