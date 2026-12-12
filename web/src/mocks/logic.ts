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
  FinalGradeCellDto,
  FinalGradeSuggestionDto,
  FinalStatusDto,
  GradingPeriodDto,
  GradingScale,
  ItemSummary,
  Module,
  MyWorkItem,
  PeriodSourceDto,
  ProgressFilterStatus,
  RuleCondition,
  Standing,
  UnmetCondition,
  WorkStatus,
} from "@/lib/api/types";
import type { UnitAbility } from "@/lib/api/hooks/units";
import { holdsFullAdmin } from "./roles";
import { getDb, NOW_ISO, uid, type Db, type DbCourse, type DbFinalGrade, type DbFinalPeriod, type DbGrade, type DbItem, type DbMember, type DbSubmission, type DbUnit, type DbUser } from "./db";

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
  if (!holdsFullAdmin(u)) throw notFound();
  return u;
}

export const publicUser = ({ password: _password, last_sign_in: _last, ...u }: DbUser) => u;

/** The abilities an administrator holds in the app, and the ones that only the console adds (ADR-0095). */
const ADMIN_IN_APP = ["courses.view_all", "courses.create"];
const ADMIN_IN_CONSOLE = ["people.manage", "roles.define"];

/** `GET /me`: the person and what counts for them in this session. */
export function meOf(user: DbUser) {
  const admin = holdsFullAdmin(user);
  const can = admin ? [...ADMIN_IN_APP, ...(consoleMode ? ADMIN_IN_CONSOLE : [])] : user.kind === "staff" ? ["courses.create"] : [];
  return { ...publicUser(user), can, console: admin };
}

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
  if (user.kind === "student") return null;
  if (holdsFullAdmin(user) && consoleMode) return new Set(ALL_ABILITIES);
  const { unitRoles, unitAbilities } = getDb();
  let held: Set<UnitAbility> | null = null;
  for (let id: string | null = unitId; id; id = unitById(id).parent_id) {
    const role = unitRoles[id]?.[user.id];
    if (role) held = new Set([...(held ?? []), ...unitAbilities[role]]);
  }
  return held;
}

/** Only an administrator in the console (ADR-0095) manages a top-level unit. */
export const isConsoleAdmin = (user: DbUser) => consoleMode && holdsFullAdmin(user);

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
  if (holdsFullAdmin(user)) return true;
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
  const assistant = !holdsFullAdmin(user) && !!m && m.role === "assistant" && !m.left_on;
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
  link: { submissions: false, graded: false },
  no_submission: { submissions: false, graded: true },
  text: { submissions: true, graded: true },
  file: { submissions: true, graded: true },
  form: { submissions: true, graded: true },
  quiz: { submissions: true, graded: true },
};

export function defaultCompletionPolicy(itemType: string): CompletionPolicyDto {
  if (itemType === "lecture" || itemType === "shared_file" || itemType === "link") return { kind: "marked" };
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
  const s = db.gradebookSettings[courseId];
  return { target: s?.target ?? "100.00", pass_mark: s?.pass_mark ?? null, layout: s?.layout ?? ("course" as const) };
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
  const possible = fromCents(items.filter((i) => !i.assignment!.is_bonus).reduce((a, i) => a + toCents(i.assignment!.max_points), 0));
  if (settings.layout === "custom") {
    const groups = db.gradebookGroups[course.id] ?? [];
    const placements = db.gradebookPlacements[course.id] ?? {};
    const validKeys = new Set(groups.map((g) => g.key));
    const unsorted = items.filter((i) => {
      const k = placements[i.id];
      return !k || !validKeys.has(k);
    }).length;
    const empty_groups = groups.filter((g) => !items.some((i) => placements[i.id] === g.key)).map((g) => g.key);
    const setup = { unsorted, empty_groups, possible, target: settings.target, reaches_target: toCents(possible) >= toCents(settings.target) };
    return { settings, groups, possible, setup };
  }
  const mods = new Map(db.modules.map((m) => [m.id, m]));
  const keys = [...new Set(items.map((i) => topModuleOf(i, db)))];
  const groups = keys.map((k) => ({ key: k, title: mods.get(k)?.title ?? "", cap: null, best_k: null, counts: true, bonus: false }));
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

// ---- final grades (ADR-0100) ----

const FINAL_STATUSES = new Set<FinalStatusDto>(["not_attested", "exempt", "passed", "failed"]);
const PERIOD_SOURCES = new Set<PeriodSourceDto>(["whole_course", "modules", "periods"]);

export function requireManageFinalGrades(courseId: string, user = requireUser()) {
  const course = courseById(courseId);
  if (!canView(user, course)) throw notFound();
  const m = memberOf(course.id, user.id);
  const grant = unitGrantOf(user, course.id);
  const allowed = holdsFullAdmin(user) || (!!m && m.role === "teacher" && !m.left_on) || grant.has("grade");
  if (!allowed) throw forbidden();
  requireNotArchived(course);
  return { course, user };
}

export function listFinalPeriods(courseId: string, db = getDb()): DbFinalPeriod[] {
  return db.finalPeriods
    .filter((p) => p.course_id === courseId)
    .sort((a, b) => a.position - b.position || a.id.localeCompare(b.id));
}

export function toGradingPeriodDto(p: DbFinalPeriod): GradingPeriodDto {
  return {
    id: p.id,
    title: p.title,
    position: p.position,
    source: p.source,
    module_ids: [...p.module_ids],
    source_period_ids: [...p.source_period_ids],
  };
}

export function initDefaultFinalPeriod(courseId: string, db = getDb()) {
  if (db.institution.mode !== "university") return;
  if (db.finalPeriods.some((p) => p.course_id === courseId)) return;
  db.finalPeriods.push({
    id: uid(`fg:period:${courseId}:final`),
    course_id: courseId,
    title: "Final",
    position: 0,
    source: "whole_course",
    module_ids: [],
    source_period_ids: [],
  });
}

export function copyFinalPeriods(fromId: string, toId: string, modMap: Map<string, string>, db = getDb()) {
  const srcPeriods = listFinalPeriods(fromId, db);
  const periodMap = new Map<string, string>();
  for (const p of srcPeriods) periodMap.set(p.id, uid(`fg:copy:${toId}:${p.id}`));
  for (const p of srcPeriods) {
    db.finalPeriods.push({
      id: periodMap.get(p.id)!,
      course_id: toId,
      title: p.title,
      position: p.position,
      source: p.source,
      module_ids: p.module_ids.map((id) => modMap.get(id) ?? id),
      source_period_ids: p.source_period_ids.map((id) => periodMap.get(id) ?? id),
    });
  }
}

export function isFinalGradeEmpty(g: DbFinalGrade): boolean {
  return (
    g.draft_score === null &&
    g.draft_status === null &&
    g.draft_comment === null &&
    g.published_score === null &&
    g.published_status === null &&
    g.published_comment === null
  );
}

export function isFinalPublishedNonEmpty(g: DbFinalGrade): boolean {
  return g.published_at !== null && (g.published_score !== null || g.published_status !== null || g.published_comment !== null);
}

export function hasFinalUnpublishedChanges(g: DbFinalGrade): boolean {
  return g.draft_score !== g.published_score || g.draft_status !== g.published_status || g.draft_comment !== g.published_comment;
}

export function hasFinalGradesInCourse(courseId: string, db = getDb()): boolean {
  const periodIds = new Set(db.finalPeriods.filter((p) => p.course_id === courseId).map((p) => p.id));
  return db.finalGrades.some((g) => periodIds.has(g.period_id) && !isFinalGradeEmpty(g));
}

export function purgeCourseFinalGrades(courseId: string, db = getDb()) {
  const periodIds = new Set(db.finalPeriods.filter((p) => p.course_id === courseId).map((p) => p.id));
  db.finalGrades = db.finalGrades.filter((g) => !periodIds.has(g.period_id));
  db.finalPeriods = db.finalPeriods.filter((p) => p.course_id !== courseId);
}

export function removeFinalModuleReferences(courseId: string, removedModuleIds: Set<string>, db = getDb()) {
  for (const p of db.finalPeriods) {
    if (p.course_id === courseId && p.source === "modules") {
      p.module_ids = p.module_ids.filter((id) => !removedModuleIds.has(id));
    }
  }
}

function hasDisallowedControlChars(text: string, allowNewlineTab: boolean): boolean {
  for (let i = 0; i < text.length; i++) {
    const code = text.charCodeAt(i);
    const isCtrl = (code >= 0 && code <= 31) || code === 127;
    if (!isCtrl) continue;
    if (allowNewlineTab && (code === 9 || code === 10 || code === 13)) continue;
    return true;
  }
  return false;
}

export function validatePeriodTitle(raw: unknown): string {
  const text = typeof raw === "string" ? raw.trim() : "";
  if (!text || [...text].length > 100 || hasDisallowedControlChars(text, false)) {
    throw bad("title", "must be 1 to 100 characters of plain text");
  }
  return text;
}

export function validatePeriodScope(
  courseId: string,
  selfId: string | null,
  source: unknown,
  moduleIds: unknown,
  sourcePeriodIds: unknown,
  db = getDb(),
): { source: PeriodSourceDto; module_ids: string[]; source_period_ids: string[] } {
  if (typeof source !== "string" || !PERIOD_SOURCES.has(source as PeriodSourceDto)) {
    throw bad("source", "must be whole_course, modules, or periods");
  }
  const src = source as PeriodSourceDto;
  const modIds = Array.isArray(moduleIds) ? moduleIds.map(String) : [];
  const srcIds = Array.isArray(sourcePeriodIds) ? sourcePeriodIds.map(String) : [];
  const errors: { field: string; message: string }[] = [];

  if (src === "whole_course") {
    if (modIds.length > 0) errors.push({ field: "module_ids", message: "must be empty when source is whole_course" });
    if (srcIds.length > 0) errors.push({ field: "source_period_ids", message: "must be empty when source is whole_course" });
  } else if (src === "modules") {
    if (srcIds.length > 0) errors.push({ field: "source_period_ids", message: "must be empty when source is modules" });
    if (new Set(modIds).size !== modIds.length) {
      errors.push({ field: "module_ids", message: "must list each module once" });
    } else if (modIds.length > 0) {
      const topIds = new Set(db.modules.filter((m) => m.course_id === courseId && !m.parent_id).map((m) => m.id));
      if (modIds.some((id) => !topIds.has(id))) {
        errors.push({ field: "module_ids", message: "must be top-level modules of this course" });
      }
    }
  } else {
    if (modIds.length > 0) errors.push({ field: "module_ids", message: "must be empty when source is periods" });
    if (srcIds.length === 0) {
      errors.push({ field: "source_period_ids", message: "rollup periods require at least one source period" });
    } else if (new Set(srcIds).size !== srcIds.length) {
      errors.push({ field: "source_period_ids", message: "must list each source period once" });
    } else if (selfId && srcIds.includes(selfId)) {
      errors.push({ field: "source_period_ids", message: "cannot reference itself" });
    } else {
      const coursePeriods = new Map(db.finalPeriods.filter((p) => p.course_id === courseId).map((p) => [p.id, p]));
      if (srcIds.some((id) => !coursePeriods.has(id))) {
        errors.push({ field: "source_period_ids", message: "must be periods of this course" });
      } else if (srcIds.some((id) => coursePeriods.get(id)?.source === "periods")) {
        errors.push({ field: "source_period_ids", message: "cannot reference another rollup period" });
      }
    }
  }

  if (errors.length > 0) throw problem(422, "Unprocessable", undefined, errors);
  return { source: src, module_ids: modIds, source_period_ids: srcIds };
}

export function formatFinalScore(scale: GradingScale, score: string): string {
  if (scale === "twelve") {
    const cents = toCents(score);
    return Number.isNaN(cents) ? score : String(Math.trunc(cents / 100));
  }
  const cents = toCents(score);
  return Number.isNaN(cents) ? score : fromCents(cents);
}

export function validateFinalGradeInput(
  scale: GradingScale,
  target: string | null,
  body: { score?: unknown; status?: unknown; comment?: unknown },
): { score: string | null; status: FinalStatusDto | null; comment: string | null } {
  const errors: { field: string; message: string }[] = [];
  const hundredTarget = target ?? "100.00";

  let parsedScore: string | null = null;
  if (body.score !== undefined && body.score !== null) {
    if (typeof body.score !== "string") {
      errors.push({ field: "score", message: "must be a decimal string" });
    } else {
      const s = body.score.trim();
      const cents = toCents(s);
      if (scale === "twelve") {
        if (!/^\d+(\.\d{1,2})?$/.test(s) || Number.isNaN(cents) || cents % 100 !== 0 || cents < 100 || cents > 1200) {
          errors.push({ field: "score", message: "must be a whole number from 1 to 12" });
        } else {
          parsedScore = String(cents / 100);
        }
      } else {
        const maxCents = toCents(hundredTarget);
        if (!/^\d+(\.\d{1,2})?$/.test(s) || Number.isNaN(cents) || cents < 0 || cents > maxCents) {
          errors.push({ field: "score", message: `must be a decimal string from 0 to ${hundredTarget} with at most two decimals` });
        } else {
          parsedScore = fromCents(cents);
        }
      }
    }
  }

  let parsedStatus: FinalStatusDto | null = null;
  if (body.status !== undefined && body.status !== null) {
    if (typeof body.status !== "string" || !FINAL_STATUSES.has(body.status as FinalStatusDto)) {
      errors.push({ field: "status", message: "invalid final status" });
    } else {
      parsedStatus = body.status as FinalStatusDto;
    }
  }

  if (body.score !== undefined && body.score !== null && body.status !== undefined && body.status !== null) {
    errors.push({ field: "status", message: "cannot set both score and status" });
  }

  let parsedComment: string | null = null;
  if (body.comment !== undefined && body.comment !== null) {
    if (typeof body.comment !== "string") {
      errors.push({ field: "comment", message: "must be a string" });
    } else {
      const trimmed = body.comment.trim();
      if (trimmed.length > 0) {
        if ([...trimmed].length > 4000 || hasDisallowedControlChars(trimmed, true)) {
          errors.push({ field: "comment", message: "must be at most 4000 characters of plain text" });
        } else {
          parsedComment = trimmed;
        }
      }
    }
  }

  if (parsedScore === null && parsedStatus === null && parsedComment !== null && (body.score === undefined || body.score === null) && (body.status === undefined || body.status === null)) {
    errors.push({ field: "comment", message: "comment requires a score or status" });
  }

  if (errors.length > 0) throw problem(422, "Unprocessable", undefined, errors);
  return { score: parsedScore, status: parsedStatus, comment: parsedComment };
}

function roundHalfUpIntFromCents(cents: number): number {
  const trunc = Math.trunc(cents / 100);
  const rem = cents % 100;
  return rem >= 50 ? trunc + 1 : trunc;
}

function roundHalfUpAvgCents(valuesCents: number[]): number {
  const sum = valuesCents.reduce((a, b) => a + b, 0);
  const n = valuesCents.length;
  const quotient = Math.floor(sum / n);
  const remainder = sum % n;
  return remainder * 2 >= n ? quotient + 1 : quotient;
}

function formatSuggestedCents(cents: number): string {
  const s = fromCents(cents);
  return s.endsWith(".00") ? s.slice(0, -3) : s;
}

function averageFinalSuggestion(
  scale: GradingScale,
  valuesCents: number[],
  courseId: string,
  unpublishedDrafts: number,
  missingSources: number,
  db = getDb(),
): FinalGradeSuggestionDto {
  if (valuesCents.length === 0) {
    return { suggested_score: null, raw_suggested: null, passed: null, unpublished_drafts: unpublishedDrafts, missing_sources: missingSources };
  }
  const rawCents = roundHalfUpAvgCents(valuesCents);
  const rawSuggested = fromCents(rawCents);
  if (scale === "twelve") {
    const roundedInt = Math.min(12, Math.max(1, roundHalfUpIntFromCents(rawCents)));
    return {
      suggested_score: String(roundedInt),
      raw_suggested: rawSuggested,
      passed: null,
      unpublished_drafts: unpublishedDrafts,
      missing_sources: missingSources,
    };
  }
  const settings = gradebookSettingsOf(courseId, db);
  const targetCents = toCents(settings.target);
  const roundedCents = Math.min(targetCents, roundHalfUpIntFromCents(rawCents) * 100);
  return {
    suggested_score: formatSuggestedCents(roundedCents),
    raw_suggested: rawSuggested,
    passed: settings.pass_mark !== null ? rawCents >= toCents(settings.pass_mark) : null,
    unpublished_drafts: unpublishedDrafts,
    missing_sources: missingSources,
  };
}

export function computeFinalPeriodSuggestion(
  scale: GradingScale,
  course: DbCourse,
  period: DbFinalPeriod,
  studentId: string,
  db = getDb(),
): FinalGradeSuggestionDto {
  if (period.source === "periods") {
    const included: number[] = [];
    let missingSources = 0;
    let childDrafts = 0;
    for (const childId of period.source_period_ids) {
      const g = db.finalGrades.find((x) => x.period_id === childId && x.student_id === studentId);
      if (g && hasFinalUnpublishedChanges(g)) childDrafts++;
      if (g?.published_status === "exempt") continue;
      if (g?.published_score != null) {
        included.push(toCents(g.published_score));
      } else {
        missingSources++;
      }
    }
    if (missingSources > 0 || included.length === 0) {
      return {
        suggested_score: null,
        raw_suggested: null,
        passed: null,
        unpublished_drafts: childDrafts,
        missing_sources: missingSources,
      };
    }
    return averageFinalSuggestion(scale, included, course.id, childDrafts, 0, db);
  }

  const visibleAssignments = db.items.filter(
    (i) => i.course_id === course.id && i.kind === "assignment" && i.assignment && itemVisibleToStudent(i, course, db),
  );
  const moduleSet = new Set(period.module_ids);
  const scoped =
    period.source === "whole_course"
      ? visibleAssignments
      : visibleAssignments.filter((i) => moduleSet.has(topModuleOf(i, db)));
  const unpublishedDrafts = scoped.filter((i) => {
    const g = gradeOf(i.id, studentId);
    return !!g && hasUnpublishedChanges(g);
  }).length;

  if (period.source === "modules" && scoped.length === 0) {
    return { suggested_score: null, raw_suggested: null, passed: null, unpublished_drafts: unpublishedDrafts, missing_sources: 0 };
  }

  if (scale === "twelve") {
    const scores = scoped
      .map((i) => publishedScoreOf(i.id, studentId, db))
      .filter((s): s is string => s !== null)
      .map(toCents);
    return averageFinalSuggestion(scale, scores, course.id, unpublishedDrafts, 0, db);
  }

  const out = courseOutcome(course.id, scoped, (id) => publishedScoreOf(id, studentId, db), db);
  const rawCents = toCents(out.total);
  const targetCents = toCents(gradebookSettingsOf(course.id, db).target);
  const suggestedCents = Math.min(targetCents, roundHalfUpIntFromCents(rawCents) * 100);
  return {
    suggested_score: formatSuggestedCents(suggestedCents),
    raw_suggested: out.total,
    passed: out.passed,
    unpublished_drafts: unpublishedDrafts,
    missing_sources: 0,
  };
}

export function buildFinalGradeCellDto(
  scale: GradingScale,
  course: DbCourse,
  period: DbFinalPeriod,
  studentId: string,
  row: DbFinalGrade | undefined,
  db = getDb(),
): FinalGradeCellDto {
  const suggestion = computeFinalPeriodSuggestion(scale, course, period, studentId, db);
  if (!row) {
    return {
      period_id: period.id,
      draft_score: null,
      draft_status: null,
      draft_comment: null,
      published_score: null,
      published_status: null,
      published_comment: null,
      published_at: null,
      has_unpublished_changes: false,
      ...suggestion,
    };
  }
  return {
    period_id: period.id,
    draft_score: row.draft_score ? formatFinalScore(scale, row.draft_score) : null,
    draft_status: row.draft_status,
    draft_comment: row.draft_comment,
    published_score: row.published_score ? formatFinalScore(scale, row.published_score) : null,
    published_status: row.published_status,
    published_comment: row.published_comment,
    published_at: row.published_at,
    has_unpublished_changes: hasFinalUnpublishedChanges(row),
    ...suggestion,
  };
}
