import { expect, test, type Page, type Response } from "@playwright/test";
import { accounts, PASSWORD, type RoleName } from "./routes";

async function signIn(page: Page, role: RoleName) {
  await page.goto("/login");
  await fillLogin(page, accounts[role]);
}

async function fillLogin(page: Page, email: string) {
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"));
  await expect(page.getByRole("navigation", { name: "Main" }).first()).toBeVisible();
}

async function switchUser(page: Page, role: RoleName) {
  await page.getByRole("button", { name: /^Account menu,/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await page.waitForURL((u) => u.pathname.startsWith("/login"));
  await fillLogin(page, accounts[role]);
}

const tab = (page: Page, name: string) => page.getByRole("tab", { name, exact: true });
const navLink = (page: Page, name: string) => page.getByRole("navigation", { name: "Main" }).first().getByRole("link", { name, exact: true });

async function openCourseByTitle(page: Page, title: string) {
  await navLink(page, "Courses").click();
  await page.waitForURL(/\/courses/);
  await page.getByRole("link", { name: new RegExp(title) }).first().click();
  await page.waitForURL(/\/course\?id=/);
  await expect(page.getByRole("heading", { name: new RegExp(title) }).first()).toBeVisible();
}

async function courseIdByTitle(page: Page, title: string): Promise<string> {
  return page.evaluate(async (t) => {
    const res = await fetch("/api/v1/me/courses?limit=100");
    const data = (await res.json()) as { items: { id: string; title: string }[] };
    return data.items.find((c) => c.title === t)!.id;
  }, title);
}

test("teacher configures item policies, pass_mark coupling, and filters the staff progress matrix", async ({ page }) => {
  await signIn(page, "teacher");
  await openCourseByTitle(page, "Algorithms and Data Structures");

  // Assignment policy: validate score_at_least bounds, then switch Merge sort implementation to marked.
  const mergeRow = page.locator("[data-kind]").filter({ hasText: "Merge sort implementation" }).first();
  await mergeRow.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  const policySelect = page.getByLabel("Completion", { exact: true });
  await policySelect.selectOption("score_at_least");
  const minPoints = page.getByLabel("Minimum points", { exact: true });
  await minPoints.fill("35");
  await minPoints.blur();
  await expect(page.getByRole("alert").filter({ hasText: "at most 30" })).toBeVisible();

  await policySelect.selectOption("marked");
  await page.getByRole("button", { name: "Save settings", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: /^Saved\.?$/ }).first()).toBeVisible();

  // Back to course via breadcrumb and set a lecture to none in LectureEditor.
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link").first().click();
  await page.waitForURL(/\/course\?id=/);

  const whyRow = page.locator("[data-kind]").filter({ hasText: "Why complexity matters" }).first();
  await whyRow.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await tab(page, "Page").click();
  const patchLecture = page.waitForResponse((r) => r.url().includes("/api/v1/items/") && r.request().method() === "PATCH");
  await page.getByLabel("Completion", { exact: true }).selectOption("none");
  const lectureRes = await patchLecture;
  expect(lectureRes.status()).toBe(200);
  await expect(page.getByRole("status").filter({ hasText: /^Saved / })).toBeVisible();

  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link").first().click();
  await page.waitForURL(/\/course\?id=/);

  // Access rule targeting a "none" item is refused (422); setting a rule on a marked item blocks switching it to "none" (409).
  const bigORow = page.locator("[data-kind]").filter({ hasText: "Big-O in practice" }).first();
  await bigORow.getByRole("button", { name: /^More actions for / }).click();
  await page.getByRole("menuitem", { name: "Access rule…" }).click();
  const ruleDialog = page.getByRole("dialog");
  await ruleDialog.getByRole("button", { name: "Add a condition" }).click();
  await ruleDialog.getByLabel("What", { exact: true }).selectOption({ label: "Foundations / Why complexity matters" });
  await ruleDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(ruleDialog.getByRole("alert")).toContainText("completion policy is none");

  await ruleDialog.getByLabel("What", { exact: true }).selectOption({ label: "Sorting / Divide and conquer" });
  await ruleDialog.getByRole("button", { name: "Save", exact: true }).click();
  await expect(ruleDialog).toHaveCount(0);

  const divideRow = page.locator("[data-kind]").filter({ hasText: "Divide and conquer" }).first();
  await divideRow.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await tab(page, "Page").click();
  const blockedPatch = page.waitForResponse((r) => r.url().includes("/api/v1/items/") && r.request().method() === "PATCH");
  await page.getByLabel("Completion", { exact: true }).selectOption("none");
  const blockedRes = await blockedPatch;
  expect(blockedRes.status()).toBe(409);
  await expect(page.getByRole("alert").filter({ hasText: "Not tracked" })).toBeVisible();
  // Restore Divide and conquer back to "marked" before leaving the editor.
  const restorePatch = page.waitForResponse((r) => r.url().includes("/api/v1/items/") && r.request().method() === "PATCH");
  await page.getByLabel("Completion", { exact: true }).selectOption("marked");
  await restorePatch;

  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link").first().click();
  await page.waitForURL(/\/course\?id=/);

  // 0-point form omits score_at_least when not saved on the item.
  const projectRow = page.locator("[data-kind]").filter({ hasText: "Course project: team and repository" }).first();
  await projectRow.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await expect(page.getByLabel("Completion", { exact: true }).locator('option[value="score_at_least"]')).toHaveCount(0);
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link").first().click();
  await page.waitForURL(/\/course\?id=/);

  // QuizBuilder: partial score_at_least omits completion_policy from autosave until valid points are entered.
  const quizRow = page.locator("[data-kind]").filter({ hasText: "Sorting quiz" }).first();
  await quizRow.getByRole("link", { name: "Edit", exact: true }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await tab(page, "Quiz").click();
  const patchStatuses: number[] = [];
  const onPatchRes = (r: Response) => {
    if (r.url().includes("/api/v1/items/") && r.request().method() === "PATCH") patchStatuses.push(r.status());
  };
  page.on("response", onPatchRes);
  await page.getByLabel("Completion", { exact: true }).selectOption("score_at_least");
  const titlePatch = page.waitForResponse((r) => r.url().includes("/api/v1/items/") && r.request().method() === "PATCH");
  await page.getByLabel("Quiz title").fill("Sorting quiz check");
  expect((await titlePatch).status()).toBe(200);
  expect(patchStatuses.every((code) => code < 400)).toBe(true);
  await expect(page.getByRole("status").filter({ hasText: "Could not save" })).toHaveCount(0);

  const validPolicyPatch = page.waitForResponse((r) => {
    if (!r.url().includes("/api/v1/items/") || r.request().method() !== "PATCH") return false;
    const body = r.request().postDataJSON() as { completion_policy?: { kind?: string; points?: string } } | null;
    return body?.completion_policy?.kind === "score_at_least" && body.completion_policy.points === "6";
  });
  await page.getByLabel("Minimum points", { exact: true }).fill("6");
  expect((await validPolicyPatch).status()).toBe(200);
  page.off("response", onPatchRes);

  const resetQuizPatch = page.waitForResponse((r) => {
    if (!r.url().includes("/api/v1/items/") || r.request().method() !== "PATCH") return false;
    const body = r.request().postDataJSON() as { title?: string; completion_policy?: { kind?: string } } | null;
    return body?.title === "Sorting quiz" && body.completion_policy?.kind === "submitted";
  });
  await page.getByLabel("Quiz title").fill("Sorting quiz");
  await page.getByLabel("Completion", { exact: true }).selectOption("submitted");
  expect((await resetQuizPatch).status()).toBe(200);

  // Graph Algorithms (CS 305) starts with pass_mark unset and 24 students across all 3 completion states.
  await openCourseByTitle(page, "Graph Algorithms");
  await tab(page, "Settings").click();
  await page.waitForURL(/\/course\/settings/);

  const completionSection = page.locator("#completion");
  const passMarkRadio = completionSection.getByRole("radio", { name: /Complete all tracked items and reach the pass mark/ });
  await expect(passMarkRadio).toBeDisabled();
  await expect(completionSection).toContainText("Set a pass mark in Gradebook → Structure first.");

  // Set pass_mark in Gradebook -> Structure.
  await tab(page, "Gradebook").click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Structure" }).click();
  await page.getByLabel("Pass mark").fill("20");
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.locator(".alert-danger")).toHaveCount(0);
  await expect(page.getByLabel("Pass mark")).toHaveValue("20");

  // Now all_tracked_and_pass_mark is enabled in Course Settings -> Completion.
  await tab(page, "Settings").click();
  await page.waitForURL(/\/course\/settings/);
  await expect(passMarkRadio).toBeEnabled();
  await expect(completionSection).toContainText("at least 20 points.");
  await passMarkRadio.check();
  await completionSection.getByRole("button", { name: "Save changes" }).click();
  await expect(completionSection.getByRole("status")).toHaveText("Saved.");

  // Trying to clear pass_mark while all_tracked_and_pass_mark is active surfaces a 409 conflict inline.
  await tab(page, "Gradebook").click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Structure" }).click();
  await page.getByLabel("Pass mark").fill("");
  const conflictRes = page.waitForResponse((r) => r.url().endsWith("/gradebook/settings") && r.request().method() === "PUT");
  await page.getByRole("button", { name: "Save settings" }).click();
  expect((await conflictRes).status()).toBe(409);
  await expect(page.locator("#gs-settings-error")).toContainText("Pass mark cannot be cleared while course completion requires it");

  // Switch back to all_tracked and inspect the staff Progress matrix.
  await tab(page, "Settings").click();
  await page.waitForURL(/\/course\/settings/);
  await completionSection.locator('input[value="all_tracked"]').check();
  await completionSection.getByRole("button", { name: "Save changes" }).click();
  await expect(completionSection.getByRole("status")).toHaveText("Saved.");

  await tab(page, "Progress").click();
  await page.waitForURL(/\/course\/progress/);
  await expect(page).toHaveTitle(/^Progress · Graph Algorithms · /);
  await expect(page.getByText("2 of 24 students completed")).toBeVisible();

  const matrix = page.getByRole("table", { name: "Student progress matrix" });
  await expect(matrix.getByRole("columnheader", { name: /Lab 2: breadth-first search/ })).toBeVisible();
  await expect(matrix.getByRole("columnheader", { name: /Shortest paths quiz/ })).toBeVisible();
  await expect(matrix.getByRole("columnheader", { name: /Breadth-first search/ })).toBeVisible();

  const rows = matrix.locator("tbody tr");
  await expect(rows).toHaveCount(24);

  const filterGroup = page.getByRole("radiogroup", { name: "Filter by status" });
  const allRadio = filterGroup.getByRole("radio", { name: "All" });
  const completedRadio = filterGroup.getByRole("radio", { name: "Completed" });
  const notStartedRadio = filterGroup.getByRole("radio", { name: "Not started" });
  await expect(allRadio).toHaveAttribute("tabindex", "0");
  await expect(completedRadio).toHaveAttribute("tabindex", "-1");
  await allRadio.focus();
  await page.keyboard.press("ArrowRight");
  await expect(completedRadio).toBeFocused();
  await expect(completedRadio).toHaveAttribute("aria-checked", "true");
  await expect(completedRadio).toHaveAttribute("tabindex", "0");
  await expect(allRadio).toHaveAttribute("tabindex", "-1");
  await expect(rows).toHaveCount(2);

  // Wrapping ArrowLeft from All lands on Not started.
  await page.keyboard.press("ArrowLeft");
  await expect(allRadio).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(notStartedRadio).toBeFocused();
  await expect(notStartedRadio).toHaveAttribute("aria-checked", "true");
  await expect(rows).toHaveCount(12);
  await page.keyboard.press("ArrowRight");
  await expect(allRadio).toBeFocused();
  await expect(rows).toHaveCount(24);

  await completedRadio.click();
  await expect(rows).toHaveCount(2);
  await expect(matrix).toContainText("Kateryna Shevchuk");
  await expect(matrix).toContainText("Mark Levin");

  await filterGroup.getByRole("radio", { name: "In progress" }).click();
  await expect(rows).toHaveCount(10);
  await expect(matrix).toContainText("Anna Bondarenko");

  await notStartedRadio.click();
  await expect(rows).toHaveCount(12);
  await expect(matrix).toContainText("Zoya Yaremchuk");

  await allRadio.click();
  await expect(rows).toHaveCount(24);

  const searchBox = page.getByRole("searchbox", { name: "Find a student" });
  await searchBox.fill("zoya.yaremchuk@northfield.edu");
  await expect(rows).toHaveCount(1);
  await expect(matrix).toContainText("Zoya Yaremchuk");

  await searchBox.fill("Bondarenko");
  await expect(rows).toHaveCount(1);
  await expect(matrix).toContainText("Anna Bondarenko");
});

test("student tracks progress, completes marked assignment and lecture to 100%, and hides progress when off", async ({ page }) => {
  await signIn(page, "teacher");
  await navLink(page, "Courses").click();
  await page.getByRole("link", { name: "New course" }).click();
  await page.waitForURL(/\/courses\/new/);
  await page.getByLabel("Course title").fill("Completion Studio");
  await page.getByLabel("Code", { exact: true }).fill("COMP 101");
  await page.getByRole("button", { name: "Create course" }).click();
  await page.waitForURL(/\/course\/settings/);

  // Create one section with a "none" lecture, a "marked" lecture, and a "marked" assignment.
  await tab(page, "Content").click();
  await page.waitForURL(/\/course\?id=/);
  await page.getByRole("button", { name: "Add section" }).click();
  await page.getByLabel("Section title").fill("Week 1");
  await page.getByRole("dialog").getByRole("button", { name: "Add section" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  const sec = page.locator("section[aria-label='Week 1']");
  await sec.getByRole("button", { name: "Lecture", exact: true }).click();
  await page.getByLabel("Title").fill("Welcome overview");
  await page.getByRole("dialog").getByRole("button", { name: "Create and edit" }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await tab(page, "Page").click();
  const nonePatch = page.waitForResponse((r) => r.url().includes("/api/v1/items/") && r.request().method() === "PATCH");
  await page.getByLabel("Completion", { exact: true }).selectOption("none");
  expect((await nonePatch).status()).toBe(200);
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByText("Published", { exact: true })).toBeVisible();
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();
  await page.waitForURL(/\/course\?id=/);

  await sec.getByRole("button", { name: "Lecture", exact: true }).click();
  await page.getByLabel("Title").fill("Lesson checklist");
  await page.getByRole("dialog").getByRole("button", { name: "Create and edit" }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByText("Published", { exact: true })).toBeVisible();
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();
  await page.waitForURL(/\/course\?id=/);

  await sec.getByRole("button", { name: "Assignment", exact: true }).click();
  await page.getByLabel("Title").fill("Practice task");
  await page.getByRole("dialog").getByRole("button", { name: "Create and edit" }).click();
  await page.waitForURL(/\/course\/item\/edit/);
  await page.getByLabel("Completion", { exact: true }).selectOption("marked");
  await page.getByRole("button", { name: "Save settings", exact: true }).click();
  await expect(page.getByRole("status").filter({ hasText: /^Saved\.?$/ }).first()).toBeVisible();
  await page.getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByText("Published", { exact: true })).toBeVisible();
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();
  await page.waitForURL(/\/course\?id=/);

  // Publish the section itself, enroll Maya, and publish the course.
  await page.getByRole("button", { name: "Publish section" }).click();
  await page.getByRole("dialog").getByRole("radio", { name: /The section and everything in it/ }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);

  await tab(page, "People").click();
  await page.getByRole("button", { name: "Add people" }).click();
  const addDlg = page.getByRole("dialog");
  await addDlg.getByLabel("Name or email").fill("Maya Okafor");
  await addDlg.getByRole("button", { name: "Add", exact: true }).click();
  await addDlg.getByRole("button", { name: "Done", exact: true }).click();

  await page.getByRole("button", { name: "Publish course" }).click();
  await page.getByRole("dialog").getByRole("button", { name: "Publish", exact: true }).click();
  await expect(page.getByText("This course is a draft.")).toHaveCount(0);

  // Switch to Maya in-page so the MSW store keeps all changes.
  await switchUser(page, "student");
  await openCourseByTitle(page, "Completion Studio");

  const progressRegion = page.getByRole("region", { name: "Course progress" });
  await expect(progressRegion).toContainText("0 of 2 completed");
  await expect(progressRegion).toContainText("0%");
  await expect(progressRegion.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "0");
  await expect(progressRegion.getByRole("progressbar")).toHaveAttribute("aria-valuemax", "2");
  await expect(progressRegion.getByText("Course completed")).toHaveCount(0);

  // Hints appear on tracked items ("Mark as done") and not on "none".
  const contentRows = page.locator("section[id^='sec-']");
  const welcomeLink = contentRows.getByRole("link", { name: /Welcome overview/ });
  const checklistLink = contentRows.getByRole("link", { name: /Lesson checklist/ });
  const practiceLink = contentRows.getByRole("link", { name: /Practice task/ });
  await expect(welcomeLink).not.toContainText("Mark as done");
  await expect(checklistLink).toContainText("Mark as done");
  await expect(practiceLink).toContainText("Mark as done");

  // "none" lecture has no DoneButton.
  await welcomeLink.click();
  await expect(page.getByRole("heading", { name: "Welcome overview" })).toBeVisible();
  await expect(page.getByRole("button", { name: "Mark as done" })).toHaveCount(0);
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();

  // Marked assignment shows DoneButton and increments course progress.
  await practiceLink.click();
  await expect(page.getByRole("heading", { name: "Practice task" })).toBeVisible();
  await page.getByRole("button", { name: "Mark as done" }).click();
  await expect(page.getByRole("button", { name: "Done", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();
  await expect(progressRegion).toContainText("1 of 2 completed");
  await expect(progressRegion).toContainText("50%");

  // Completing the second tracked item reaches 100% and shows the Course completed badge.
  await checklistLink.click();
  await expect(page.getByRole("heading", { name: "Lesson checklist" })).toBeVisible();
  await page.getByRole("button", { name: "Mark as done" }).click();
  await expect(page.getByRole("button", { name: "Done", exact: true })).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link", { name: "COMP 101" }).click();
  await expect(progressRegion).toContainText("2 of 2 completed");
  await expect(progressRegion).toContainText("100%");
  await expect(progressRegion).toContainText("Course completed");
  await expect(progressRegion.getByRole("progressbar")).toHaveAttribute("aria-valuenow", "2");

  // Teacher sees Maya completed in the matrix, then turns course completion off.
  await switchUser(page, "teacher");
  await openCourseByTitle(page, "Completion Studio");
  await tab(page, "Progress").click();
  await expect(page.getByText("1 of 1 students completed")).toBeVisible();
  await expect(page.getByRole("table", { name: "Student progress matrix" })).toContainText("Maya Okafor");
  await expect(page.getByRole("table", { name: "Student progress matrix" })).toContainText("2 / 2");

  await tab(page, "Settings").click();
  const completionSection = page.locator("#completion");
  await completionSection.locator('input[value="off"]').check();
  await completionSection.getByRole("button", { name: "Save changes" }).click();
  await expect(completionSection.getByRole("status")).toHaveText("Saved.");

  // Student sees no progress bar and no completion requirement hints when mode is off.
  await switchUser(page, "student");
  await openCourseByTitle(page, "Completion Studio");
  await expect(contentRows.getByRole("link", { name: /Lesson checklist/ })).not.toContainText("Mark as done");
  await expect(contentRows.getByRole("link", { name: /Practice task/ })).not.toContainText("Mark as done");
  await expect(page.getByRole("region", { name: "Course progress" })).toHaveCount(0);
  await expect(page.getByRole("progressbar")).toHaveCount(0);
});

test("student cannot open progress tab or matrix, and unit viewer follows view_grades vs settings permissions", async ({ page }) => {
  await signIn(page, "student");
  const cs201 = await courseIdByTitle(page, "Algorithms and Data Structures");
  await page.goto(`/course?id=${cs201}`);
  await expect(tab(page, "Content")).toBeVisible();
  await expect(tab(page, "Progress")).toHaveCount(0);

  await page.goto(`/course/progress?id=${cs201}`);
  await expect(page.getByRole("heading", { name: "We can't find that page" })).toBeVisible();
  await expect(page.getByRole("table", { name: "Student progress matrix" })).toHaveCount(0);

  // Unit viewer (Faculty of Science) sees read-only Progress matrix on Databases (Computer Science) and no Settings tab,
  // and cannot open progress for a course outside their unit.
  await signIn(page, "viewer");
  await navLink(page, "Units").click();
  await page.getByRole("treeitem", { name: "Computer Science" }).click();
  await page.getByRole("link", { name: /Databases/ }).click();
  await expect(tab(page, "Progress")).toBeVisible();
  await expect(tab(page, "Settings")).toHaveCount(0);
  await expect(page.getByRole("region", { name: "Course progress" })).toHaveCount(0);
  await tab(page, "Progress").click();
  await expect(page.getByRole("table", { name: "Student progress matrix" })).toBeVisible();

  await page.goto(`/course/progress?id=${cs201}`);
  await expect(page.getByRole("heading", { name: "We can't find that page" })).toBeVisible();
  await expect(page.getByRole("table", { name: "Student progress matrix" })).toHaveCount(0);

  // Archived course keeps Completion settings read-only.
  await signIn(page, "teacher");
  const archivedId = await courseIdByTitle(page, "Programming Fundamentals");
  await page.goto(`/course/settings?id=${archivedId}`);
  const completionSection = page.locator("#completion");
  await expect(completionSection.getByRole("radio").first()).toBeDisabled();
  await expect(completionSection.getByRole("button", { name: "Save changes" })).toHaveCount(0);
});
