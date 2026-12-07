import { http, HttpResponse } from "msw";
import { MOCK_NOW } from "@/lib/clock";
import type {
  ApplySuggestedResponse,
  FinalGradeBoardResponse,
  FinalGradeBoardRowDto,
  FinalGradeHistoryEntryDto,
  MyCourseFinalGradesResponse,
  MyFinalGradesCourseEntryDto,
  MyFinalGradesResponse,
  PeriodPresetKind,
  PublishGradesResponse,
  StudentPeriodFinalGradeDto,
} from "@/lib/api/types";
import { getDb, uid, type DbFinalGrade, type DbFinalPeriod } from "../db";
import {
  activeStudentUsers,
  buildFinalGradeCellDto,
  canView,
  computeFinalPeriodSuggestion,
  courseById,
  forbidden,
  formatFinalScore,
  gradebookSettingsOf,
  hasFinalUnpublishedChanges,
  isFinalGradeEmpty,
  isFinalPublishedNonEmpty,
  listFinalPeriods,
  memberOf,
  notFound,
  paged,
  problem,
  requireManageFinalGrades,
  requireStaff,
  requireUser,
  termName,
  toGradingPeriodDto,
  userById,
  validateFinalGradeInput,
  validatePeriodScope,
  validatePeriodTitle,
} from "../logic";

const A = "/api/v1";

function findPeriodInCourse(courseId: string, periodId: string): DbFinalPeriod {
  const period = getDb().finalPeriods.find((p) => p.course_id === courseId && p.id === periodId);
  if (!period) throw notFound();
  return period;
}

function activeStudentIds(courseId: string): string[] {
  return activeStudentUsers(courseId).map((u) => u.id);
}

function validateActiveTargets(courseId: string, rawIds: unknown): string[] {
  if (rawIds === undefined || rawIds === null) return activeStudentIds(courseId);
  if (!Array.isArray(rawIds)) {
    throw problem(422, "Validation failed", undefined, [{ field: "student_ids", message: "must be a list of student ids" }]);
  }
  const active = new Set(activeStudentIds(courseId));
  const errors: { field: string; message: string }[] = [];
  const ids = rawIds.map(String);
  ids.forEach((id, idx) => {
    if (!active.has(id)) {
      errors.push({ field: `student_ids[${idx}]`, message: "is not a current student of the course" });
    }
  });
  if (errors.length > 0) throw problem(422, "Unprocessable", undefined, errors);
  return [...new Set(ids)];
}

function findOrCreateFinalGrade(periodId: string, studentId: string): DbFinalGrade {
  const db = getDb();
  let row = db.finalGrades.find((g) => g.period_id === periodId && g.student_id === studentId);
  if (!row) {
    row = {
      period_id: periodId,
      student_id: studentId,
      draft_score: null,
      draft_status: null,
      draft_comment: null,
      published_score: null,
      published_status: null,
      published_comment: null,
      published_at: null,
      history: [],
    };
    db.finalGrades.push(row);
  }
  return row;
}

function nextHistoryId(periodId: string, studentId: string, count: number): string {
  return uid(`fg:hist:${periodId}:${studentId}:${count}:${Date.now()}`);
}

function publishedPeriodsForStudent(courseId: string, studentId: string): StudentPeriodFinalGradeDto[] {
  const db = getDb();
  const scale = db.institution.grading_scale;
  const periods = listFinalPeriods(courseId, db);
  const out: StudentPeriodFinalGradeDto[] = [];
  for (const period of periods) {
    const g = db.finalGrades.find((x) => x.period_id === period.id && x.student_id === studentId);
    if (!g || !isFinalPublishedNonEmpty(g)) continue;
    out.push({
      period_id: period.id,
      period_title: period.title,
      position: period.position,
      source: period.source,
      score: g.published_score ? formatFinalScore(scale, g.published_score) : null,
      status: g.published_status,
      comment: g.published_comment,
      published_at: g.published_at!,
    });
  }
  return out;
}

export const finalGradeHandlers = [
  http.get(`${A}/courses/:id/final-grades/periods`, ({ params }) => {
    const { course } = requireStaff(String(params.id), "view_grades");
    return HttpResponse.json(listFinalPeriods(course.id).map(toGradingPeriodDto));
  }),

  http.post(`${A}/courses/:id/final-grades/periods`, async ({ request, params }) => {
    const { course } = requireManageFinalGrades(String(params.id));
    const b = (await request.json()) as {
      title?: unknown;
      source?: unknown;
      module_ids?: unknown;
      source_period_ids?: unknown;
    };
    const title = validatePeriodTitle(b.title);
    const scope = validatePeriodScope(course.id, null, b.source, b.module_ids, b.source_period_ids);
    const db = getDb();
    const existing = listFinalPeriods(course.id, db);
    const position = existing.length === 0 ? 0 : Math.max(...existing.map((p) => p.position)) + 1;
    const period: DbFinalPeriod = {
      id: uid(`fg:period:${course.id}:${db.finalPeriods.length}:${title}`),
      course_id: course.id,
      title,
      position,
      ...scope,
    };
    db.finalPeriods.push(period);
    return HttpResponse.json(toGradingPeriodDto(period), { status: 201 });
  }),

  http.post(`${A}/courses/:id/final-grades/periods/preset`, async ({ request, params }) => {
    const { course } = requireManageFinalGrades(String(params.id));
    const db = getDb();
    if (listFinalPeriods(course.id, db).length > 0) {
      throw problem(409, "Conflict", "periods already exist for this course");
    }
    const b = (await request.json()) as { preset?: PeriodPresetKind };
    if (b.preset === "school_year") {
      const sem1: DbFinalPeriod = {
        id: uid(`fg:period:${course.id}:sem1`),
        course_id: course.id,
        title: "Semester 1",
        position: 0,
        source: "modules",
        module_ids: [],
        source_period_ids: [],
      };
      const sem2: DbFinalPeriod = {
        id: uid(`fg:period:${course.id}:sem2`),
        course_id: course.id,
        title: "Semester 2",
        position: 1,
        source: "modules",
        module_ids: [],
        source_period_ids: [],
      };
      const year: DbFinalPeriod = {
        id: uid(`fg:period:${course.id}:year`),
        course_id: course.id,
        title: "Year",
        position: 2,
        source: "periods",
        module_ids: [],
        source_period_ids: [sem1.id, sem2.id],
      };
      db.finalPeriods.push(sem1, sem2, year);
    } else if (b.preset === "single_final") {
      db.finalPeriods.push({
        id: uid(`fg:period:${course.id}:final`),
        course_id: course.id,
        title: "Final",
        position: 0,
        source: "whole_course",
        module_ids: [],
        source_period_ids: [],
      });
    } else {
      throw problem(422, "Validation failed", undefined, [{ field: "preset", message: "must be school_year or single_final" }]);
    }
    return HttpResponse.json(listFinalPeriods(course.id, db).map(toGradingPeriodDto), { status: 201 });
  }),

  http.patch(`${A}/courses/:id/final-grades/periods/:periodId`, async ({ request, params }) => {
    const { course } = requireManageFinalGrades(String(params.id));
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const b = (await request.json()) as {
      title?: unknown;
      source?: unknown;
      module_ids?: unknown;
      source_period_ids?: unknown;
      position?: unknown;
    };

    const nextTitle = b.title !== undefined && b.title !== null ? validatePeriodTitle(b.title) : period.title;
    let nextPos = period.position;
    if (b.position !== undefined && b.position !== null) {
      if (typeof b.position !== "number" || !Number.isInteger(b.position) || b.position < 0) {
        throw problem(422, "Validation failed", undefined, [{ field: "position", message: "must be at least 0" }]);
      }
      nextPos = b.position;
    }

    const db = getDb();
    const nextSource = b.source !== undefined && b.source !== null ? b.source : period.source;
    if (
      period.source !== "periods" &&
      nextSource === "periods" &&
      db.finalPeriods.some((p) => p.course_id === course.id && p.source === "periods" && p.source_period_ids.includes(period.id))
    ) {
      throw problem(409, "Conflict", "a period referenced by a rollup period cannot become a rollup");
    }

    const rawModIds =
      b.module_ids !== undefined && b.module_ids !== null
        ? b.module_ids
        : nextSource === "modules" && period.source === "modules"
          ? period.module_ids
          : [];
    const rawSrcIds =
      b.source_period_ids !== undefined && b.source_period_ids !== null
        ? b.source_period_ids
        : nextSource === "periods" && period.source === "periods"
          ? period.source_period_ids
          : [];
    const scope = validatePeriodScope(course.id, period.id, nextSource, rawModIds, rawSrcIds, db);

    period.title = nextTitle;
    period.position = nextPos;
    period.source = scope.source;
    period.module_ids = scope.module_ids;
    period.source_period_ids = scope.source_period_ids;

    return HttpResponse.json(toGradingPeriodDto(period));
  }),

  http.put(`${A}/courses/:id/final-grades/periods/order`, async ({ request, params }) => {
    const { course } = requireManageFinalGrades(String(params.id));
    const b = (await request.json()) as { period_ids?: unknown };
    const requested = Array.isArray(b.period_ids) ? b.period_ids.map(String) : [];
    const db = getDb();
    const existing = listFinalPeriods(course.id, db);
    const existingSet = new Set(existing.map((p) => p.id));
    const requestedSet = new Set(requested);
    if (
      requested.length !== existing.length ||
      requestedSet.size !== requested.length ||
      existing.some((p) => !requestedSet.has(p.id)) ||
      requested.some((id) => !existingSet.has(id))
    ) {
      throw problem(422, "Unprocessable", undefined, [{ field: "period_ids", message: "must list every period of this course once" }]);
    }
    requested.forEach((id, idx) => {
      const p = existing.find((x) => x.id === id);
      if (p) p.position = idx;
    });
    return HttpResponse.json(listFinalPeriods(course.id, db).map(toGradingPeriodDto));
  }),

  http.delete(`${A}/courses/:id/final-grades/periods/:periodId`, ({ params }) => {
    const { course } = requireManageFinalGrades(String(params.id));
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const db = getDb();
    if (db.finalGrades.some((g) => g.period_id === period.id && !isFinalGradeEmpty(g))) {
      throw problem(409, "Conflict", "this period has final grades");
    }
    if (db.finalPeriods.some((p) => p.course_id === course.id && p.source === "periods" && p.source_period_ids.includes(period.id))) {
      throw problem(409, "Conflict", "this period is referenced by a rollup period");
    }
    db.finalGrades = db.finalGrades.filter((g) => g.period_id !== period.id);
    db.finalPeriods = db.finalPeriods.filter((p) => p.id !== period.id);
    return new HttpResponse(null, { status: 204 });
  }),

  http.get(`${A}/courses/:id/final-grades`, ({ request, params }) => {
    const { course } = requireStaff(String(params.id), "view_grades");
    const db = getDb();
    const periods = listFinalPeriods(course.id, db);
    const periodIds = new Set(periods.map((p) => p.id));
    const scale = db.institution.grading_scale;
    const settings = scale === "hundred" ? gradebookSettingsOf(course.id, db) : null;

    const activeIds = new Set(activeStudentUsers(course.id, db).map((u) => u.id));
    const candidateIds = new Set<string>(activeIds);
    for (const g of db.finalGrades) {
      if (periodIds.has(g.period_id) && !isFinalGradeEmpty(g)) {
        candidateIds.add(g.student_id);
      }
    }

    const students = [...candidateIds]
      .map((id) => db.users.find((u) => u.id === id))
      .filter((u): u is NonNullable<typeof u> => !!u)
      .sort((a, b) => a.surname.localeCompare(b.surname) || a.name.localeCompare(b.name) || a.id.localeCompare(b.id));

    const url = new URL(request.url);
    const limit = Math.min(Number(url.searchParams.get("limit") ?? 50) || 50, 200);
    const start = Number(url.searchParams.get("cursor") ?? 0) || 0;
    const slice = students.slice(start, start + limit);

    const rows: FinalGradeBoardRowDto[] = slice.map((u) => {
      const cells = periods.map((p) => {
        const row = db.finalGrades.find((g) => g.period_id === p.id && g.student_id === u.id);
        return buildFinalGradeCellDto(scale, course, p, u.id, row, db);
      });
      return {
        user_id: u.id,
        name: u.name,
        surname: u.surname,
        former: !activeIds.has(u.id),
        cells,
      };
    });

    const response: FinalGradeBoardResponse = {
      periods: periods.map(toGradingPeriodDto),
      grading_scale: scale,
      target: settings?.target ?? null,
      pass_mark: settings?.pass_mark ?? null,
      rows,
      next_cursor: start + limit < students.length ? String(start + limit) : null,
    };
    return HttpResponse.json(response);
  }),

  http.put(`${A}/courses/:id/final-grades/periods/:periodId/students/:studentId`, async ({ request, params }) => {
    const { course, user } = requireManageFinalGrades(String(params.id));
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const studentId = String(params.studentId);
    const db = getDb();
    const member = memberOf(course.id, studentId);
    const studentUser = db.users.find((u) => u.id === studentId);
    const periodIds = new Set(listFinalPeriods(course.id, db).map((p) => p.id));
    const hasFormerRows = db.finalGrades.some(
      (g) => g.student_id === studentId && periodIds.has(g.period_id) && !isFinalGradeEmpty(g),
    );

    if (!member || member.role !== "student" || !studentUser) {
      if (hasFormerRows) {
        throw problem(409, "Conflict", "the student is no longer on the roster, their final grades are read-only");
      }
      throw notFound();
    }
    if (member.left_on || studentUser.status !== "active") {
      throw problem(409, "Conflict", "the student is no longer on the roster, their final grades are read-only");
    }

    const scale = db.institution.grading_scale;
    const target = scale === "hundred" ? gradebookSettingsOf(course.id, db).target : null;
    const body = (await request.json()) as { score?: unknown; status?: unknown; comment?: unknown };
    const validated = validateFinalGradeInput(scale, target, body);

    const row = findOrCreateFinalGrade(period.id, studentId);
    row.draft_score = validated.score;
    row.draft_status = validated.status;
    row.draft_comment = validated.comment;
    row.history.unshift({
      id: nextHistoryId(period.id, studentId, row.history.length),
      action: "save_draft",
      score: validated.score,
      status: validated.status,
      comment: validated.comment,
      actor_id: user.id,
      at: MOCK_NOW.toISOString(),
    });

    return HttpResponse.json(buildFinalGradeCellDto(scale, course, period, studentId, row, db));
  }),

  http.post(`${A}/courses/:id/final-grades/periods/:periodId/apply-suggested`, async ({ request, params }) => {
    const { course, user } = requireManageFinalGrades(String(params.id));
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const b = (await request.json()) as { student_ids?: unknown; overwrite?: boolean };
    const targets = validateActiveTargets(course.id, b.student_ids);
    const overwrite = Boolean(b.overwrite);
    const db = getDb();
    const scale = db.institution.grading_scale;

    let applied_count = 0;
    let skipped_count = 0;

    for (const studentId of targets) {
      const suggestion = computeFinalPeriodSuggestion(scale, course, period, studentId, db);
      if (suggestion.suggested_score == null) {
        skipped_count++;
        continue;
      }
      const existing = db.finalGrades.find((g) => g.period_id === period.id && g.student_id === studentId);
      const existingEmpty = !existing || (existing.draft_score === null && existing.draft_status === null);
      if (!overwrite && !existingEmpty) {
        skipped_count++;
        continue;
      }
      const row = findOrCreateFinalGrade(period.id, studentId);
      const formatted = formatFinalScore(scale, suggestion.suggested_score);
      row.draft_score = formatted;
      row.draft_status = null;
      row.history.unshift({
        id: nextHistoryId(period.id, studentId, row.history.length),
        action: "apply_suggested",
        score: formatted,
        status: null,
        comment: row.draft_comment,
        actor_id: user.id,
        at: MOCK_NOW.toISOString(),
      });
      applied_count++;
    }

    const res: ApplySuggestedResponse = { applied_count, skipped_count };
    return HttpResponse.json(res);
  }),

  http.post(`${A}/courses/:id/final-grades/periods/:periodId/publish`, async ({ request, params }) => {
    const { course, user } = requireManageFinalGrades(String(params.id));
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const b = (await request.json()) as { student_ids?: unknown };
    const targets = new Set(validateActiveTargets(course.id, b.student_ids));
    const db = getDb();

    const published: string[] = [];
    for (const row of db.finalGrades) {
      if (row.period_id !== period.id || !targets.has(row.student_id)) continue;
      if (!hasFinalUnpublishedChanges(row)) continue;
      row.published_score = row.draft_score;
      row.published_status = row.draft_status;
      row.published_comment = row.draft_comment;
      row.published_at =
        row.draft_score === null && row.draft_status === null && row.draft_comment === null
          ? null
          : MOCK_NOW.toISOString();
      row.history.unshift({
        id: nextHistoryId(period.id, row.student_id, row.history.length),
        action: "publish",
        score: row.published_score,
        status: row.published_status,
        comment: row.published_comment,
        actor_id: user.id,
        at: MOCK_NOW.toISOString(),
      });
      published.push(row.student_id);
    }

    const res: PublishGradesResponse = { published };
    return HttpResponse.json(res);
  }),

  http.get(`${A}/courses/:id/final-grades/periods/:periodId/students/:studentId/history`, ({ request, params }) => {
    const { course } = requireStaff(String(params.id), "view_grades");
    const period = findPeriodInCourse(course.id, String(params.periodId));
    const studentId = String(params.studentId);
    const db = getDb();
    const row = db.finalGrades.find((g) => g.period_id === period.id && g.student_id === studentId);
    const items: FinalGradeHistoryEntryDto[] = (row?.history ?? []).map((h) => {
      const actor = h.actor_id ? userById(h.actor_id) : null;
      return {
        id: h.id,
        action: h.action,
        score: h.score,
        status: h.status,
        comment: h.comment,
        actor: actor ? { user_id: actor.id, name: actor.name, surname: actor.surname } : null,
        at: h.at,
      };
    });
    return paged(items, request);
  }),

  http.get(`${A}/courses/:id/my-final-grades`, ({ params }) => {
    const user = requireUser();
    const course = courseById(String(params.id));
    const db = getDb();
    const m = memberOf(course.id, user.id);
    const isActiveStudent =
      !!m && m.role === "student" && !m.left_on && course.kind === "regular" && course.status !== "draft";
    const periods = publishedPeriodsForStudent(course.id, user.id);

    if (!isActiveStudent && periods.length === 0) {
      if (!canView(user, course)) throw notFound();
      throw forbidden();
    }

    const scale = db.institution.grading_scale;
    const target = scale === "hundred" ? gradebookSettingsOf(course.id, db).target : null;
    const res: MyCourseFinalGradesResponse = {
      course_id: course.id,
      grading_scale: scale,
      target,
      periods,
    };
    return HttpResponse.json(res);
  }),

  http.get(`${A}/me/final-grades`, () => {
    const user = requireUser();
    const db = getDb();
    const scale = db.institution.grading_scale;
    const courses: MyFinalGradesCourseEntryDto[] = [];

    for (const course of db.courses) {
      if (course.kind !== "regular") continue;
      const m = memberOf(course.id, user.id);
      if (!m || m.role !== "student") continue;
      const former = !!m.left_on;
      if (!former && course.status === "draft") continue;
      const periods = publishedPeriodsForStudent(course.id, user.id);
      if (periods.length === 0) continue;

      courses.push({
        course_id: course.id,
        course_title: course.title,
        course_code: course.code,
        term_name: termName(course),
        former,
        grading_scale: scale,
        target: scale === "hundred" ? gradebookSettingsOf(course.id, db).target : null,
        periods,
      });
    }

    const res: MyFinalGradesResponse = { courses };
    return HttpResponse.json(res);
  }),
];
