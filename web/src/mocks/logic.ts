import { HttpResponse } from "msw";
import { MOCK_NOW } from "@/lib/clock";
import { fromCents, sumPoints, toCents } from "@/lib/points";
import type { FormConfig, QuizConfig, QuizQuestion } from "@/lib/api/gaps";
import type {
  AccessRule,
  CompletionMode,
  CompletionPolicyDto,
  ContentModule,
  ContentTree,
  CourseCan,
  ItemSummary,
  Module,
  MyWorkItem,
  ProgressFilterStatus,
  RuleCondition,
  Standing,
  UnmetCondition,
  WorkStatus,
} from "@/lib/api/types";
import type { UnitAbility } from "@/lib/api/hooks/units";
import { getDb, NOW_ISO, type Db, type DbCourse, type DbGrade, type DbItem, type DbMember, type DbSubmission, type DbUnit, type DbUser } from "./db";

export const SESSION_KEY = "vumlo.mock.session";

export function problem(status: number, title: string, detail?: string, errors?: { field: string; message: string }[]): Response {
  return HttpResponse.json(
    { type: "about:blank", title, status, ...(detail ? { detail } : {}), ...(errors ? { errors } : {}) },
    { status, headers: { "Content-Type": "application/problem+json" } },
  );
}

export const notFound = () => problem(404, "Not found");
export const forbidden = () => problem(403, "Forbidden");

export function sessionUser(): DbUser | null {
  const id = localStorage.getItem(SESSION_KEY);
  const u = id ? getDb().users.find((x) => x.id === id) : undefined;
  return u && u.status === "active" ? u : null;
}

export function requireUser(): DbUser {
  const u = sessionUser();
  if (!u) throw problem(401, "Unauthorized");
  return u;
}

export function requireAdmin(): DbUser {
  const u = requireUser();
  if (u.role !== "admin") throw notFound();
  return u;
}

export const publicUser = ({ password: _password, last_sign_in: _last, ...u }: DbUser) => u;

export function userById(id: string): DbUser {
  const u = getDb().users.find((x) => x.id === id);
  if (!u) throw notFound();
  return u;
}

export const fullName = (u: Pick<DbUser, "name" | "surname">) => `${u.name} ${u.surname}`;
export const teacherName = (u: Pick<DbUser, "name" | "surname">) => `Dr. ${u.name} ${u.surname}`;

// ---- courses and access ----

export function courseById(id: string): DbCourse {
  const c = getDb().courses.find((x) => x.id === id);
  if (!c) throw notFound();
  return c;
}

export function memberOf(courseId: string, userId: string): DbMember | undefined {
  return getDb().members.find((m) => m.course_id === courseId && m.user_id === userId);
}

// ---- units and grants (ADR-0094) ----

let consoleMode = false;
/** Called by the admin console's mock (`web-admin/src/mocks/start.ts`): there an admin holds every ability on every unit; in the app nobody does (ADR-0095). */
export function runAsConsole() {
  consoleMode = true;
}

const ALL_ABILITIES: UnitAbility[] = ["view_grades", "edit_content", "grade", "manage_roster", "manage_courses", "manage_units"];

export function unitById(id: string): DbUnit {
  const u = getDb().units.find((x) => x.id === id);
  if (!u) throw notFound();
  return u;
}

/** Is `id` the unit `ancestor` or below it? */
export function unitInside(id: string, ancestor: string): boolean {
  const parent = unitById(id).parent_id;
  return id === ancestor || (parent !== null && unitInside(parent, ancestor));
}

/** What the user's roles on a unit and the units above it let them do, or null when no role covers it. A student holds none. */
export function grantOn(user: DbUser, unitId: string): Set<UnitAbility> | null {
  if (user.role === "student") return null;
  if (user.role === "admin" && consoleMode) return new Set(ALL_ABILITIES);
  const { unitRoles, unitAbilities } = getDb();
  let held: Set<UnitAbility> | null = null;
  for (let id: string | null = unitId; id; id = unitById(id).parent_id) {
    const role = unitRoles[id]?.[user.id];
    if (role) held = new Set([...(held ?? []), ...unitAbilities[role]]);
  }
  return held;
}

/** Only an administrator in the console (ADR-0095) manages a top-level unit. */
export const isConsoleAdmin = (user: DbUser) => consoleMode && user.role === "admin";

/** The unit a new course is created in: none, or one the user may put courses into (`manage_courses`), as the server checks it. */
export function unitForNewCourse(user: DbUser, raw: unknown): string | null {
  if (raw == null) return null;
  const id = String(raw);
  if (!getDb().units.some((u) => u.id === id)) throw problem(422, "Validation failed", undefined, [{ field: "unit_id", message: "no such unit" }]);
  if (!grantOn(user, id)?.has("manage_courses")) throw forbidden();
  return id;
}

/** The abilities the user's unit roles give them in a course: empty without a grant. */
export function unitGrantOf(user: DbUser, courseId: string): Set<UnitAbility> {
  const unit = courseById(courseId).unit_id;
  return (unit && grantOn(user, unit)) || new Set();
}

/** Owner, enrolled teacher or assistant, or an administrator. */
function onStaff(user: DbUser, course: DbCourse): boolean {
  if (user.role === "admin") return true;
  const m = memberOf(course.id, user.id);
  return !!m && (m.role === "teacher" || m.role === "assistant") && !m.left_on;
}

/** Staff of the course, or anyone a unit role covers it for (a viewer included; what they may change is `requireStaff`'s question). */
export function isStaff(user: DbUser, course: DbCourse): boolean {
  return onStaff(user, course) || (!!course.unit_id && grantOn(user, course.unit_id) !== null);
}

/** What the caller may do in the course, for the web app: staff everything, a unit grant what its abilities map to, anyone else nothing. */
export function canOf(user: DbUser, course: DbCourse): CourseCan {
  const staff = onStaff(user, course);
  const g = unitGrantOf(user, course.id);
  const m = memberOf(course.id, user.id);
  const assistant = user.role !== "admin" && !!m && m.role === "assistant" && !m.left_on;
  const can = staff
    ? {
        view_grades: true,
        edit_content: true,
        grade: true,
        manage_roster: true,
        manage_course: true,
        manage_progress: true,
        manage_final_grades: !assistant || g.has("grade"),
      }
    : {
        view_grades: g.has("view_grades"),
        edit_content: g.has("edit_content"),
        grade: g.has("grade"),
        manage_roster: g.has("manage_roster"),
        manage_course: g.has("manage_courses"),
        manage_progress: g.has("edit_content") || g.has("manage_courses"),
        manage_final_grades: g.has("grade"),
      };
  // An archived course is read only: every write reads as false (`access::course_can`, ADR-0048). Restoring, deleting and handing it over are not in `can`.
  return course.status === "archived"
    ? { ...can, edit_content: false, grade: false, manage_roster: false, manage_course: false, manage_progress: false, manage_final_grades: false }
    : can;
}

/** Students see a course only once it is published (or archived, read only) and only when on its roster. */
export function canView(user: DbUser, course: DbCourse): boolean {
  if (isStaff(user, course)) return true;
  const m = memberOf(course.id, user.id);
  return !!m && course.status !== "draft";
}

export function requireView(courseId: string, user = requireUser()) {
  const course = courseById(courseId);
  if (!canView(user, course)) throw notFound();
  return { course, user, staff: isStaff(user, course) };
}

/**
 * Staff of the course (and an admin) pass. Someone who reaches it through a unit passes only with `ability`, the one the server's
 * action maps to (ADR-0094, spec 5). `null` is for what a unit never allows: deleting a course and handing it to another owner.
 */
export function requireStaff(courseId: string, ability: UnitAbility | null, user = requireUser()) {
  return requireStaffAny(courseId, ability ? [ability] : [], user);
}

export function requireStaffAny(courseId: string, abilities: UnitAbility[], user = requireUser()) {
  const course = courseById(courseId);
  if (!canView(user, course)) throw notFound();
  const grant = unitGrantOf(user, course.id);
  if (!onStaff(user, course) && !abilities.some((ability) => grant.has(ability))) throw forbidden();
  return { course, user };
}

export function requireNotArchived(course: DbCourse) {
  if (course.status === "archived") throw problem(409, "Conflict", "the course is archived");
}

export const activeStudents = (courseId: string, db = getDb()) =>
  db.members.filter((m) => m.course_id === courseId && m.role === "student" && !m.left_on);

export function activeStudentUsers(courseId: string, db = getDb()): DbUser[] {
  return activeStudents(courseId, db)
    .map((m) => db.users.find((u) => u.id === m.user_id))
    .filter((u): u is DbUser => !!u && u.status === "active");
}

export function ownerOf(course: DbCourse): DbUser {
  return userById(course.owner_id);
}

export function termName(course: DbCourse): string | null {
  return getDb().terms.find((t) => t.id === course.term_id)?.name ?? null;
}

export function termEnded(course: DbCourse): boolean {
  const t = getDb().terms.find((x) => x.id === course.term_id);
  return !!t && new Date(`${t.ends_on}T23:59:59+03:00`) < MOCK_NOW;
}

// ---- content ----

export function moduleOf(item: DbItem): Module {
  const m = getDb().modules.find((x) => x.id === item.module_id);
  if (!m) throw notFound();
  return m;
}

export function itemById(id: string): DbItem {
  const i = getDb().items.find((x) => x.id === id);
  if (!i) throw notFound();
  return i;
}

/** The rule of ADR-0010: course, module, parent module, and item published and publish_at reached. */
export function itemVisibleToStudent(item: DbItem, course: DbCourse, db = getDb()): boolean {
  const m = db.modules.find((x) => x.id === item.module_id);
  if (!m) return false;
  const parent = m.parent_id ? db.modules.find((x) => x.id === m.parent_id) : undefined;
  const reached = (d: string | null | undefined) => !d || new Date(d) <= MOCK_NOW;
  return (
    course.status !== "draft" &&
    m.status === "published" &&
    reached(m.publish_at) &&
    (!parent || (parent.status === "published" && reached(parent.publish_at))) &&
    item.status === "published" &&
    reached(item.publish_at)
  );
}

export const summary = (i: DbItem, access?: { access_rule?: AccessRule | null; standing?: Standing | null }): ItemSummary => ({
  id: i.id, kind: i.kind, type: i.type, title: i.title, status: i.status, publish_at: i.publish_at, position: i.position,
  completion_policy: i.completion_policy,
  ...(access?.access_rule !== undefined ? { access_rule: access.access_rule } : {}),
  ...(access?.standing !== undefined ? { standing: access.standing } : {}),
  ...(i.assignment ? { assignment: stripConfig(i.assignment) } : {}),
});

function stripConfig(a: NonNullable<DbItem["assignment"]>) {
  const { config: _config, ...rest } = a;
  return rest;
}

export function contentTree(course: DbCourse, staff: boolean, userId?: string): ContentTree {
  const db = getDb();
  const visible = (i: DbItem) => staff || itemVisibleToStudent(i, course, db);
  const modOk = (m: Module) => staff || (m.status === "published" && (!m.publish_at || new Date(m.publish_at) <= MOCK_NOW));
  const standings = !staff && userId ? computeCourseStandings(course, userId, db) : null;
  const modAccess = (m: Module) => (staff ? { access_rule: m.access_rule ?? null } : { access_rule: null, standing: standings?.module(m.id) ?? null });
  const itemAccess = (i: DbItem) => (staff ? { access_rule: i.access_rule ?? null } : { access_rule: null, standing: standings?.item(i.id) ?? null });
  const tops = db.modules.filter((m) => m.course_id === course.id && !m.parent_id).sort((a, b) => a.position - b.position);
  const modules: ContentModule[] = tops.filter(modOk).map((m) => ({
    ...m,
    ...modAccess(m),
    submodules: db.modules
      .filter((s) => s.parent_id === m.id && modOk(s))
      .sort((a, b) => a.position - b.position)
      .map((s) => ({
        ...s,
        ...modAccess(s),
        items: db.items.filter((i) => i.module_id === s.id && visible(i)).sort((a, b) => a.position - b.position).map((i) => summary(i, itemAccess(i))),
      })),
    items: db.items.filter((i) => i.module_id === m.id && visible(i)).sort((a, b) => a.position - b.position).map((i) => summary(i, itemAccess(i))),
  }));
  return { modules };
}

/** Every item the caller sees, in tree order. */
export function flatItems(course: DbCourse, staff: boolean): DbItem[] {
  const tree = contentTree(course, staff);
  const ids = tree.modules.flatMap((m) => [...m.items, ...m.submodules.flatMap((s) => s.items)].map((i) => i.id));
  return ids.map((id) => itemById(id));
}

// ---- submissions, grades, status ----

export function submissionOf(assignmentId: string, studentId: string): DbSubmission | undefined {
  return getDb().submissions.find((s) => s.assignment_id === assignmentId && s.student_id === studentId);
}

export function gradeOf(assignmentId: string, studentId: string): DbGrade | undefined {
  return getDb().grades.find((g) => g.assignment_id === assignmentId && g.student_id === studentId);
}

export const isPublished = (g: DbGrade | undefined) => !!g && g.published_at !== null && (g.published_score !== null || g.published_feedback !== null);

export function dueIn(item: DbItem): { open: boolean; closed: boolean } {
  const a = item.assignment;
  if (!a?.due_at) return { open: true, closed: false };
  const past = new Date(a.due_at) < MOCK_NOW;
  const closed = past && !(a.accept_late && (!a.late_until || new Date(a.late_until) > MOCK_NOW));
  return { open: !closed, closed };
}

export function workStatus(item: DbItem, studentId: string): WorkStatus {
  const sub = submissionOf(item.id, studentId);
  if (isPublished(gradeOf(item.id, studentId))) return "graded";
  if (item.type === "no_submission") return "in_class";
  if (sub && sub.attempts.length > 0) return "submitted";
  if (sub?.draft) return "draft";
  return dueIn(item).closed ? "missed" : "not_started";
}

export function workItem(item: DbItem, studentId: string): MyWorkItem {
  const g = gradeOf(item.id, studentId);
  const pub = isPublished(g);
  const a = item.assignment!;
  return {
    assignment_id: item.id, course_id: item.course_id, title: item.title, type: item.type,
    due_at: a.due_at ?? null, class_on: item.class_on ?? null, max_points: a.max_points, status: workStatus(item, studentId),
    score: pub ? (g!.published_score ?? null) : null, published_at: pub ? g!.published_at : null,
    draft_saved_at: submissionOf(item.id, studentId)?.draft?.updated_at ?? null,
  };
}

export function hasUnpublishedChanges(g: DbGrade): boolean {
  return g.draft_score !== g.published_score || g.draft_feedback !== g.published_feedback;
}

// ---- quizzes ----

export const quizOf = (item: DbItem) => item.assignment?.config as unknown as QuizConfig;
export const formOf = (item: DbItem) => item.assignment?.config as unknown as FormConfig;

/** Students never receive the answer key (ADR-0023). */
export function studentConfig(item: DbItem): Record<string, unknown> {
  const a = item.assignment!;
  if (item.type === "quiz") {
    const q = quizOf(item);
    return {
      ...q,
      questions: q.questions.map(({ correct: _c, answer: _a, tolerance: _t, grading_notes: _g, ...rest }) => rest),
    } as unknown as Record<string, unknown>;
  }
  return a.config;
}

export function scoreQuestion(q: QuizQuestion, answer: string | string[] | undefined): string | null {
  const pts = toCents(q.points);
  if (answer === undefined || answer === "" || (Array.isArray(answer) && answer.length === 0)) return "0.00";
  if (q.type === "single") return answer === q.correct?.[0] ? q.points : "0.00";
  if (q.type === "multi") {
    const picked = Array.isArray(answer) ? answer : [answer];
    const right = (q.correct ?? []).length;
    const good = picked.filter((p) => q.correct?.includes(p)).length;
    const bad = picked.length - good;
    if (!q.partial_credit) return good === right && bad === 0 ? q.points : "0.00";
    return fromCents(Math.max(0, Math.round((pts * (good - bad)) / right)));
  }
  if (q.type === "number") {
    const diff = Math.abs(Number(String(answer).replace(",", ".")) - Number(q.answer));
    return diff <= Number(q.tolerance ?? 0) ? q.points : "0.00";
  }
  return null;
}

export function autoScore(item: DbItem, answers: Record<string, string | string[]>): string {
  const parts = quizOf(item).questions.map((q) => scoreQuestion(q, answers[q.id]) ?? "0.00");
  return sumPoints(parts);
}

// ---- paging ----

export function paged<T>(items: T[], request: Request) {
  const url = new URL(request.url);
  const limit = Math.min(Number(url.searchParams.get("limit") ?? 50) || 50, 200);
  const start = Number(url.searchParams.get("cursor") ?? 0) || 0;
  const slice = items.slice(start, start + limit);
  return HttpResponse.json({ items: slice, next_cursor: start + limit < items.length ? String(start + limit) : null });
}

export function decimal(input: unknown, field: string, max?: string): string {
  const s = typeof input === "string" ? input.trim() : "";
  if (!/^\d+(\.\d{1,2})?$/.test(s)) throw problem(422, "Validation failed", undefined, [{ field, message: "Use a number with at most two decimals, for example 7.5" }]);
  if (max && toCents(s) > toCents(max)) throw problem(422, "Validation failed", undefined, [{ field, message: `The score can be at most ${max}` }]);
  return fromCents(toCents(s));
}

// ---- the `file` assignment type: the server's rules for its config and its content (content/types/file.rs) ----

const bad = (field: string, message: string) => problem(422, "Unprocessable", undefined, [{ field, message }]);

const IMAGE_MIMES = new Set(["image/png", "image/jpeg", "image/gif", "image/webp"]);

/** Where a document is stored: the editor profile, and for a student's own work whose upload may be named. */
export type DocPlace = { profile: "full" | "student" | "question" | "option"; userId?: string; assignmentId?: string };

/**
 * What the server refuses in the `image` and `file` blocks of a document (ADR-0025, ADR-0069): a `file` block in a profile without it,
 * a file that is unknown, swept or somebody else's, and an `image` block whose file is not a PNG, JPEG, GIF or WebP. `path` is
 * where the document sits in the request, so an error names `body.blocks[2].props.file_id`.
 */
export function documentErrors(doc: unknown, place: DocPlace, path: string): { field: string; message: string }[] {
  const blocks = (doc as { blocks?: unknown } | null | undefined)?.blocks;
  if (!Array.isArray(blocks)) return [];
  const stored = getDb().files;
  const errors: { field: string; message: string }[] = [];
  type Block = { type?: string; props?: { file_id?: string }; children?: Block[] };
  // The server checks every block, nested ones too (a list item or a quote may hold a picture).
  const walk = (list: Block[], prefix: string) => list.forEach((b, i) => {
    if (b?.type !== "image" && b?.type !== "file") return void (Array.isArray(b?.children) && walk(b.children, `${prefix}[${i}].children`));
    const at = `${prefix}[${i}]`;
    if (b.type === "file" && (place.profile === "question" || place.profile === "option")) return void errors.push({ field: `${at}.type`, message: "a file block is not allowed here" });
    const id = b.props?.file_id;
    const file = typeof id === "string" ? stored.get(id) : undefined;
    // A student's file is usable in that student's drafts and attempts of the assignment it was uploaded for, new draft after an earlier attempt included;
    // another student's file, another assignment's and an item's (no owner) are not.
    const own = place.assignmentId === undefined || (file?.owner === place.userId && file?.target === `assignment:${place.assignmentId}`);
    if (!file || !own) errors.push({ field: `${at}.props.file_id`, message: `the file ${String(id)} cannot be used here` });
    else if (b.type === "image" && !IMAGE_MIMES.has(file.mime)) errors.push({ field: `${at}.props.file_id`, message: "an image block needs a PNG, JPEG, GIF or WebP file" });
  });
  walk(blocks as Block[], `${path}.blocks`);
  return errors;
}

/** Throws the 422 the server answers with when a document has a block it refuses. */
export function checkDocument(doc: unknown, place: DocPlace, path: string) {
  const errors = documentErrors(doc, place, path);
  if (errors.length) throw problem(422, "Unprocessable", undefined, errors);
}

/** The config of a `file` assignment as the server reads it: only `max_files` (1 to 20, default 5) and `accept`. */
export function fileSettings(config: Record<string, unknown>): { max: number; accept: string[] } {
  for (const key of Object.keys(config)) if (key !== "max_files" && key !== "accept") throw bad("config", `unknown field \`${key}\`: the file type has only \`max_files\` and \`accept\``);
  const max = "max_files" in config ? config.max_files : 5;
  if (typeof max !== "number" || !Number.isInteger(max) || max < 1 || max > 20) throw bad("config", "`max_files` must be a whole number from 1 to 20");
  const accept = "accept" in config ? config.accept : [];
  if (!Array.isArray(accept)) throw bad("config", "`accept` must be a list of extensions");
  if (accept.length > 30) throw bad("config", "`accept` has at most 30 entries");
  accept.forEach((entry, i) => {
    if (typeof entry !== "string" || !/^\.[a-z0-9]{1,16}$/.test(entry)) throw bad("config", `\`accept[${i}]\` must be a dot and 1 to 16 lowercase letters or digits, like \`.pdf\``);
    if (accept.indexOf(entry) !== i) throw bad("config", `\`accept[${i}]\` is listed twice`);
  });
  return { max, accept: accept as string[] };
}

/**
 * What the server refuses in the content of a `file` draft (or attempt, with `submit`): other keys, too many or repeated files,
 * a file that is not this student's upload for this assignment, a name outside `accept`, and, on submit, no file at all.
 */
export function checkFileContent(item: DbItem, userId: string, content: unknown, submit: boolean): { files: string[]; comment?: unknown } {
  const { max, accept } = fileSettings(item.assignment!.config);
  if (typeof content !== "object" || content === null || Array.isArray(content)) throw bad("", "must be an object");
  const c = content as Record<string, unknown>;
  if (Object.keys(c).some((k) => k !== "files" && k !== "comment")) throw bad("", "has only `files` and `comment`");
  const files = "files" in c ? c.files : [];
  if (!Array.isArray(files)) throw bad("files", "must be a list of file ids");
  const errors: { field: string; message: string }[] = [];
  if (files.length > max) errors.push({ field: "files", message: "has more files than the assignment takes" });
  const stored = getDb().files;
  files.forEach((id, i) => {
    const file = typeof id === "string" ? stored.get(id) : undefined;
    if (typeof id !== "string") errors.push({ field: `files[${i}]`, message: "must be a file id" });
    else if (files.indexOf(id) !== i) errors.push({ field: `files[${i}]`, message: "is listed twice" });
    else if (!file || file.owner !== userId || file.target !== `assignment:${item.id}`) errors.push({ field: `files[${i}]`, message: "the file cannot be used here" });
    else if (accept.length > 0 && !accept.some((e) => file.name.toLowerCase().endsWith(e))) errors.push({ field: `files[${i}]`, message: "is not a file type this assignment takes" });
  });
  errors.push(...documentErrors(c.comment, { profile: "student", userId, assignmentId: item.id }, "content.comment"));
  if (errors.length) throw problem(422, "Unprocessable", undefined, errors);
  if (submit && files.length === 0) throw bad("files", "add at least one file before you submit");
  // A comment with nothing in it is not kept.
  const comment = c.comment as { blocks?: { type?: string; content?: { text?: string }[] }[] } | undefined;
  const blank = !comment || (comment.blocks ?? []).every((b) => b.type === "paragraph" && (b.content ?? []).every((r) => !(r.text ?? "").trim()));
  return { files: files as string[], ...(blank ? {} : { comment }) };
}

// ---- gradebook settings, completion policies, access rules, and course progress (ADR-0089, ADR-0092, ADR-0099) ----

type Capabilities = { submissions: boolean; graded: boolean };
const BUILTIN_CAPABILITIES: Record<string, Capabilities> = {
  lecture: { submissions: false, graded: false },
  shared_file: { submissions: false, graded: false },
  no_submission: { submissions: false, graded: true },
  text: { submissions: true, graded: true },
  file: { submissions: true, graded: true },
  form: { submissions: true, graded: true },
  quiz: { submissions: true, graded: true },
};

export function defaultCompletionPolicy(itemType: string): CompletionPolicyDto {
  if (itemType === "lecture" || itemType === "shared_file") return { kind: "marked" };
  if (itemType === "no_submission") return { kind: "graded" };
  return { kind: "submitted" };
}

export function resolveCompletionPolicy(
  itemType: string,
  effectiveMaxPoints: string | null,
  input: CompletionPolicyDto,
): CompletionPolicyDto {
  const cap = BUILTIN_CAPABILITIES[itemType];
  if (!cap) throw bad("completion_policy", "unknown activity type");
  const validKind = (["none", "marked", "submitted", "graded", "score_at_least"] as const).includes(input.kind);
  if (!validKind) throw bad("completion_policy", "invalid completion policy");
  const allowed =
    input.kind === "none" ||
    input.kind === "marked" ||
    (input.kind === "submitted" && cap.submissions) ||
    ((input.kind === "graded" || input.kind === "score_at_least") && cap.graded);
  if (!allowed) throw bad("completion_policy", "this activity type does not support this completion policy");

  if (input.kind !== "score_at_least") {
    if (input.points != null) throw bad("completion_policy.points", "points are only used with score_at_least");
    return { kind: input.kind };
  }
  if (effectiveMaxPoints == null) throw bad("completion_policy", "this activity type does not support this completion policy");
  const raw = typeof input.points === "string" ? input.points.trim() : "";
  if (!/^\d+(\.\d{1,2})?$/.test(raw)) {
    throw bad("completion_policy.points", "must be above 0 and at most what the assignment is worth, with at most two decimals");
  }
  const cents = toCents(raw);
  if (Number.isNaN(cents) || cents <= 0 || cents > toCents(effectiveMaxPoints)) {
    throw bad("completion_policy.points", "must be above 0 and at most what the assignment is worth");
  }
  return { kind: "score_at_least", points: fromCents(cents) };
}

export function courseModeOf(courseId: string, db = getDb()): CompletionMode {
  return db.completionModes[courseId] ?? "all_tracked";
}

export function gradebookSettingsOf(courseId: string, db = getDb()) {
  return { ...(db.gradebookSettings[courseId] ?? { target: "100.00", pass_mark: null }), layout: "course" as const };
}

function topModuleOf(item: DbItem, db = getDb()): string {
  const m = db.modules.find((x) => x.id === item.module_id);
  if (!m) throw notFound();
  return m.parent_id ?? m.id;
}

export function courseOutcome(courseId: string, items: DbItem[], score: (id: string) => string | null, db = getDb()) {
  const { target, pass_mark } = gradebookSettingsOf(courseId, db);
  const sums = new Map<string, number>();
  for (const i of items) {
    const key = topModuleOf(i, db);
    sums.set(key, (sums.get(key) ?? 0) + (toCents(score(i.id) ?? "0") || 0));
  }
  const earned = [...sums.values()].reduce((a, b) => a + b, 0);
  const total = Math.min(earned, toCents(target));
  return {
    total: fromCents(total),
    earned: fromCents(earned),
    passed: pass_mark === null ? null : total >= toCents(pass_mark),
    groups: [...sums].map(([key, c]) => ({ key, total: fromCents(c), capped: false, dropped: [] as string[] })),
  };
}

export function gradebookLayout(course: DbCourse, items: DbItem[], db = getDb()) {
  const settings = gradebookSettingsOf(course.id, db);
  const mods = new Map(db.modules.map((m) => [m.id, m]));
  const keys = [...new Set(items.map((i) => topModuleOf(i, db)))];
  const groups = keys.map((k) => ({ key: k, title: mods.get(k)?.title ?? "", cap: null, best_k: null, counts: true, bonus: false }));
  const possible = fromCents(items.filter((i) => !i.assignment!.is_bonus).reduce((a, i) => a + toCents(i.assignment!.max_points), 0));
  const setup = { unsorted: 0, empty_groups: [] as string[], possible, target: settings.target, reaches_target: toCents(possible) >= toCents(settings.target) };
  return { settings, groups, possible, setup };
}

export function publishedScoreOf(itemId: string, studentId: string, db = getDb()): string | null {
  const g = db.grades.find((x) => x.assignment_id === itemId && x.student_id === studentId);
  return g && g.published_at !== null && g.published_score !== null ? g.published_score : null;
}

export function publishedCourseTotal(course: DbCourse, studentId: string, db = getDb()): string {
  const graded = db.items.filter(
    (i) => i.course_id === course.id && i.assignment && toCents(i.assignment.max_points) > 0 && itemVisibleToStudent(i, course, db),
  );
  return courseOutcome(course.id, graded, (id) => publishedScoreOf(id, studentId, db), db).total;
}

export function isItemPolicyMet(item: DbItem, studentId: string, db = getDb()): boolean {
  const sub = db.submissions.find((s) => s.assignment_id === item.id && s.student_id === studentId);
  const submitted = (sub?.attempts.length ?? 0) > 0;
  const pubScore = publishedScoreOf(item.id, studentId, db);
  const graded = pubScore !== null;
  const marked = !!db.itemMarks[item.id]?.[studentId];

  switch (item.completion_policy.kind) {
    case "none":
      return false;
    case "marked":
      return marked;
    case "submitted":
      return submitted || graded;
    case "graded":
      return graded;
    case "score_at_least":
      return pubScore !== null && toCents(pubScore) >= toCents(item.completion_policy.points ?? "0");
  }
}

function itemCompletionTimestamp(item: DbItem, studentId: string, db: Db): string {
  const mark = db.itemMarks[item.id]?.[studentId];
  const pubAt = db.grades.find((x) => x.assignment_id === item.id && x.student_id === studentId)?.published_at;
  const subAt = db.submissions.find((s) => s.assignment_id === item.id && s.student_id === studentId)?.attempts[0]?.submitted_at;
  if (item.completion_policy.kind === "marked") return mark ?? NOW_ISO;
  if (item.completion_policy.kind === "graded" || item.completion_policy.kind === "score_at_least") return pubAt ?? NOW_ISO;
  return subAt ?? pubAt ?? NOW_ISO;
}

export function visibleTrackedItems(course: DbCourse, db = getDb()): DbItem[] {
  const modById = new Map(db.modules.filter((m) => m.course_id === course.id).map((m) => [m.id, m]));
  return db.items
    .filter((i) => i.course_id === course.id && i.completion_policy.kind !== "none" && itemVisibleToStudent(i, course, db))
    .sort((a, b) => {
      const ma = modById.get(a.module_id)!;
      const mb = modById.get(b.module_id)!;
      const pa = ma.parent_id ? modById.get(ma.parent_id) : undefined;
      const pb = mb.parent_id ? modById.get(mb.parent_id) : undefined;
      return (
        (pa?.position ?? ma.position) - (pb?.position ?? mb.position) ||
        Number(ma.parent_id !== null) - Number(mb.parent_id !== null) ||
        ma.position - mb.position ||
        a.position - b.position ||
        a.id.localeCompare(b.id)
      );
    });
}

export function isCourseComplete(
  mode: CompletionMode,
  trackedCount: number,
  completedCount: number,
  passMark: string | null,
  currentTotal: string | null,
): boolean {
  if (mode === "off") return false;
  const allTrackedDone = trackedCount > 0 && completedCount >= trackedCount;
  if (mode === "all_tracked") return allTrackedDone;
  return allTrackedDone && passMark !== null && currentTotal !== null && toCents(currentTotal) >= toCents(passMark);
}

export function matchesProgressStatus(status: ProgressFilterStatus, courseCompleted: boolean, completedCount: number): boolean {
  switch (status) {
    case "all":
      return true;
    case "completed":
      return courseCompleted;
    case "in_progress":
      return !courseCompleted && completedCount > 0;
    case "not_started":
      return !courseCompleted && completedCount === 0;
  }
}

export function evaluateItemCompletion(
  item: DbItem,
  studentId: string,
  nowIso = MOCK_NOW.toISOString(),
  allowAnnounce = true,
  db = getDb(),
) {
  const course = db.courses.find((c) => c.id === item.course_id);
  if (!course) return;
  const nowMet = isItemPolicyMet(item, studentId, db);
  const byItem = (db.itemCompletions[item.id] ??= {});
  const existing = byItem[studentId];

  if (nowMet) {
    const active = activeStudentUsers(course.id, db).some((u) => u.id === studentId);
    const visible = course.kind === "regular" && course.status === "published" && itemVisibleToStudent(item, course, db);
    const shouldAnnounce = allowAnnounce && active && visible && !existing?.completed_announced_at;
    byItem[studentId] = {
      completed_at: existing?.completed_at ?? nowIso,
      completed_announced_at: existing?.completed_announced_at ?? (shouldAnnounce ? nowIso : null),
    };
    return;
  }

  if (existing?.completed_announced_at) {
    byItem[studentId] = { completed_at: null, completed_announced_at: existing.completed_announced_at };
  } else {
    delete byItem[studentId];
  }
}

export function evaluateCourseCompletionForStudent(
  course: DbCourse,
  studentId: string,
  nowIso = MOCK_NOW.toISOString(),
  allowAnnounce = true,
  db = getDb(),
  allowArchivedBackfill = false,
) {
  const live = course.kind === "regular" && (course.status === "published" || (allowArchivedBackfill && course.status === "archived"));
  if (!live) return;

  const byCourse = (db.courseCompletions[course.id] ??= {});
  const existing = byCourse[studentId];
  const isActive = activeStudentUsers(course.id, db).some((u) => u.id === studentId);
  const mode = courseModeOf(course.id, db);
  if (!isActive || mode === "off") {
    if (existing?.completed_announced_at) {
      byCourse[studentId] = { completed_at: null, completed_announced_at: existing.completed_announced_at };
    } else {
      delete byCourse[studentId];
    }
    return;
  }

  const tracked = visibleTrackedItems(course, db);
  const completedCount = tracked.filter((i) => db.itemCompletions[i.id]?.[studentId]?.completed_at != null).length;
  const passMark = mode === "all_tracked_and_pass_mark" && db.institution.grading_scale === "hundred" ? gradebookSettingsOf(course.id, db).pass_mark : null;
  const currentTotal = passMark !== null ? publishedCourseTotal(course, studentId, db) : null;
  const nowMet = isCourseComplete(mode, tracked.length, completedCount, passMark, currentTotal);

  if (nowMet) {
    const canAnnounce = allowAnnounce && course.status === "published";
    const announceAt = existing?.completed_announced_at ?? (canAnnounce ? nowIso : null);
    byCourse[studentId] = { completed_at: existing?.completed_at ?? nowIso, completed_announced_at: announceAt };
    return;
  }

  if (existing?.completed_announced_at) {
    byCourse[studentId] = { completed_at: null, completed_announced_at: existing.completed_announced_at };
  } else {
    delete byCourse[studentId];
  }
}

export function recheckCourseProgress(courseId: string, nowIso = MOCK_NOW.toISOString(), db = getDb()) {
  const course = db.courses.find((c) => c.id === courseId);
  if (!course || course.kind !== "regular" || course.status !== "published") return;
  const courseItems = db.items.filter((i) => i.course_id === courseId);
  const studentIds = new Set<string>(activeStudentUsers(courseId, db).map((u) => u.id));
  for (const item of courseItems) {
    for (const sid of Object.keys(db.itemCompletions[item.id] ?? {})) studentIds.add(sid);
    for (const sid of Object.keys(db.itemMarks[item.id] ?? {})) studentIds.add(sid);
  }
  for (const sid of Object.keys(db.courseCompletions[courseId] ?? {})) studentIds.add(sid);

  for (const item of courseItems) {
    for (const sid of studentIds) evaluateItemCompletion(item, sid, nowIso, true, db);
  }
  for (const sid of studentIds) evaluateCourseCompletionForStudent(course, sid, nowIso, true, db);
}

export function backfillSeedProgress(db: Db) {
  for (const course of db.courses) {
    if (course.kind !== "regular" || course.status === "draft") continue;
    const courseItems = db.items.filter((i) => i.course_id === course.id);
    const students = activeStudentUsers(course.id, db);
    for (const item of courseItems) {
      for (const student of students) {
        if (!isItemPolicyMet(item, student.id, db)) continue;
        const ts = itemCompletionTimestamp(item, student.id, db);
        const visible = itemVisibleToStudent(item, course, db);
        (db.itemCompletions[item.id] ??= {})[student.id] = {
          completed_at: ts,
          completed_announced_at: visible ? ts : null,
        };
      }
    }
    for (const student of students) {
      evaluateCourseCompletionForStudent(course, student.id, NOW_ISO, false, db, true);
      const rec = db.courseCompletions[course.id]?.[student.id];
      if (rec?.completed_at && !rec.completed_announced_at) {
        rec.completed_announced_at = rec.completed_at;
      }
    }
  }
}

// ---- access rules & standing (ADR-0092, ADR-0099) ----

type RuleOwner = { kind: "item" | "module"; id: string };
const nodeKey = (kind: "item" | "module", id: string) => `${kind}:${id}`;

export function hasCompletedRuleForItem(courseId: string, itemId: string, db = getDb()): boolean {
  const matches = (rule: AccessRule | null | undefined) =>
    !!rule?.all.some((c) => c.kind === "completed" && c.item_id === itemId);
  return (
    db.items.some((i) => i.course_id === courseId && matches(i.access_rule)) ||
    db.modules.some((m) => m.course_id === courseId && matches(m.access_rule))
  );
}

export function removeRuleReferences(courseId: string, deletedItemIds: Set<string>, deletedModuleIds: Set<string>, db = getDb()) {
  const clean = (rule: AccessRule | null | undefined): AccessRule | null | undefined => {
    if (!rule) return rule;
    const all = rule.all.filter((c) => !(c.item_id && deletedItemIds.has(c.item_id)) && !(c.module_id && deletedModuleIds.has(c.module_id)));
    return all.length > 0 ? { all } : null;
  };
  for (const m of db.modules.filter((x) => x.course_id === courseId)) m.access_rule = clean(m.access_rule);
  for (const i of db.items.filter((x) => x.course_id === courseId)) i.access_rule = clean(i.access_rule);
}

export function validateAccessRule(courseId: string, owner: RuleOwner, rawRule: unknown, db = getDb()): AccessRule | null {
  if (rawRule === null) return null;
  if (typeof rawRule !== "object" || Array.isArray(rawRule) || !Array.isArray((rawRule as { all?: unknown }).all)) {
    throw bad("access_rule", "must contain an `all` list");
  }
  const rawList = (rawRule as { all: unknown[] }).all;
  if (rawList.length > 10) throw bad("access_rule.all", "has at most 10 conditions");

  const ownerKey = nodeKey(owner.kind, owner.id);
  const conditions: RuleCondition[] = rawList.map((entry, idx) => {
    const field = (name: string) => `access_rule.all[${idx}].${name}`;
    if (typeof entry !== "object" || entry === null || Array.isArray(entry)) throw bad(field("item_id"), "invalid condition");
    const c = entry as Record<string, unknown>;
    const itemId = typeof c.item_id === "string" && c.item_id ? c.item_id : null;
    const moduleId = typeof c.module_id === "string" && c.module_id ? c.module_id : null;
    const points = typeof c.points === "string" ? c.points.trim() : null;

    if (c.kind === "completed") {
      if (c.points != null) throw bad(field("points"), "a completed condition has no points");
      if ((itemId && moduleId) || (!itemId && !moduleId)) throw bad(field("item_id"), "name either an item or a module");
      if (itemId) {
        if (nodeKey("item", itemId) === ownerKey) throw bad(field("item_id"), "cannot wait for itself");
        const target = db.items.find((i) => i.id === itemId && i.course_id === courseId);
        if (!target) throw bad(field("item_id"), "is not in this course");
        if (target.completion_policy.kind === "none") {
          throw bad(field("item_id"), "cannot require completion of an item whose completion policy is none");
        }
        return { kind: "completed", item_id: itemId };
      }
      if (nodeKey("module", moduleId!) === ownerKey) throw bad(field("module_id"), "cannot wait for itself");
      const mod = db.modules.find((m) => m.id === moduleId && m.course_id === courseId);
      if (!mod) throw bad(field("module_id"), "is not in this course");
      return { kind: "completed", module_id: moduleId! };
    }

    if (c.kind === "score_at_least") {
      if (!itemId || !points) throw bad(field("item_id"), "a score condition names an assignment and the points");
      if (nodeKey("item", itemId) === ownerKey) throw bad(field("item_id"), "cannot wait for itself");
      const target = db.items.find((i) => i.id === itemId && i.course_id === courseId);
      if (!target) throw bad(field("item_id"), "is not in this course");
      if (!target.assignment) throw bad(field("item_id"), "is not an assignment");
      if (!/^\d+(\.\d{1,2})?$/.test(points) || toCents(points) <= 0 || toCents(points) > toCents(target.assignment.max_points)) {
        throw bad(field("points"), "must be above 0 and at most what the assignment is worth");
      }
      return { kind: "score_at_least", item_id: itemId, points: fromCents(toCents(points)) };
    }

    throw bad(field("kind"), "unknown condition kind");
  });

  // Check for dependency cycles across all nodes of the course.
  const courseMods = db.modules.filter((m) => m.course_id === courseId);
  const courseItems = db.items.filter((i) => i.course_id === courseId);
  const modParent = new Map(courseMods.map((m) => [m.id, m.parent_id ?? null]));
  const itemMod = new Map(courseItems.map((i) => [i.id, i.module_id]));
  const rules = new Map<string, RuleCondition[]>();
  for (const m of courseMods) if (m.access_rule?.all.length) rules.set(nodeKey("module", m.id), m.access_rule.all);
  for (const i of courseItems) if (i.access_rule?.all.length) rules.set(nodeKey("item", i.id), i.access_rule.all);
  if (conditions.length > 0) rules.set(ownerKey, conditions);
  else rules.delete(ownerKey);

  const chain = (k: string): string[] => {
    const out = [k];
    const [kind, id] = k.split(":") as ["item" | "module", string];
    const mId = kind === "item" ? itemMod.get(id) : id;
    if (kind === "item" && mId) out.push(nodeKey("module", mId));
    const pId = mId ? modParent.get(mId) : null;
    if (pId) out.push(nodeKey("module", pId));
    return out;
  };
  const waitsFor = (k: string): string[] => {
    const targets = chain(k).flatMap((o) =>
      (rules.get(o) ?? []).map((c) => (c.module_id ? nodeKey("module", c.module_id) : nodeKey("item", c.item_id!))),
    );
    if (k.startsWith("module:")) {
      const mId = k.slice("module:".length);
      for (const it of courseItems) {
        const home = it.module_id;
        if (home === mId || modParent.get(home) === mId) targets.push(nodeKey("item", it.id));
      }
    }
    return targets;
  };

  const marks = new Map<string, "on" | "clear">();
  const hasCycle = (k: string): boolean => {
    const m = marks.get(k);
    if (m === "on") return true;
    if (m === "clear") return false;
    marks.set(k, "on");
    if (waitsFor(k).some(hasCycle)) return true;
    marks.set(k, "clear");
    return false;
  };
  const allKeys = [...courseItems.map((i) => nodeKey("item", i.id)), ...courseMods.map((m) => nodeKey("module", m.id))];
  if (allKeys.some(hasCycle)) {
    throw bad("access_rule", "would lock part of the course until something that waits for it is done");
  }

  return conditions.length > 0 ? { all: conditions } : null;
}

export function computeCourseStandings(course: DbCourse, studentId: string, db = getDb()) {
  const reached = (d: string | null | undefined) => !d || new Date(d) <= MOCK_NOW;
  const visibleMods = db.modules.filter((m) => m.course_id === course.id && m.status === "published" && reached(m.publish_at));
  const visModIds = new Set(visibleMods.map((m) => m.id));
  const visMods = visibleMods.filter((m) => !m.parent_id || visModIds.has(m.parent_id));
  const modMap = new Map(visMods.map((m) => [m.id, m]));
  const visItems = db.items.filter((i) => i.course_id === course.id && itemVisibleToStudent(i, course, db));
  const itemMap = new Map(visItems.map((i) => [i.id, i]));
  const trackedSet = new Set(visItems.filter((i) => i.completion_policy.kind !== "none").map((i) => i.id));
  const doneSet = new Set(visItems.filter((i) => trackedSet.has(i.id) && isItemPolicyMet(i, studentId, db)).map((i) => i.id));

  const isNodeDone = (kind: "item" | "module", id: string): boolean => {
    if (kind === "item") return trackedSet.has(id) && doneSet.has(id);
    const itemsUnder = visItems.filter((i) => {
      if (!trackedSet.has(i.id)) return false;
      const m = modMap.get(i.module_id);
      return !!m && (m.id === id || m.parent_id === id);
    });
    return itemsUnder.length > 0 && itemsUnder.every((i) => doneSet.has(i.id));
  };

  const isMet = (c: RuleCondition): boolean => {
    if (c.kind === "completed") {
      return c.module_id ? isNodeDone("module", c.module_id) : isNodeDone("item", c.item_id!);
    }
    const pubScore = c.item_id && itemMap.has(c.item_id) ? publishedScoreOf(c.item_id, studentId, db) : null;
    return pubScore !== null && toCents(pubScore) >= toCents(c.points ?? "0");
  };

  const titleOf = (c: RuleCondition): string | null =>
    c.module_id ? (modMap.get(c.module_id)?.title ?? null) : (itemMap.get(c.item_id!)?.title ?? null);

  const unmet = (rules: (AccessRule | null | undefined)[]): UnmetCondition[] => {
    const out: UnmetCondition[] = [];
    const seen = new Set<string>();
    for (const rule of rules) {
      for (const c of rule?.all ?? []) {
        if (!isMet(c)) {
          const key = `${c.kind}:${c.item_id ?? ""}:${c.module_id ?? ""}:${c.points ?? ""}`;
          if (!seen.has(key)) {
            seen.add(key);
            out.push({ condition: c, title: titleOf(c) });
          }
        }
      }
    }
    return out;
  };

  return {
    module(moduleId: string): Standing {
      const m = modMap.get(moduleId);
      const parent = m?.parent_id ? modMap.get(m.parent_id) : undefined;
      return { done: isNodeDone("module", moduleId), locked: unmet([m?.access_rule, parent?.access_rule]) };
    },
    item(itemId: string): Standing {
      const it = itemMap.get(itemId);
      const m = it ? modMap.get(it.module_id) : undefined;
      const parent = m?.parent_id ? modMap.get(m.parent_id) : undefined;
      return { done: isNodeDone("item", itemId), locked: unmet([it?.access_rule, m?.access_rule, parent?.access_rule]) };
    },
  };
}
