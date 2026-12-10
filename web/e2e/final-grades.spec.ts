import { expect, test, type Page } from "@playwright/test";
import { accounts, PASSWORD, type RoleName } from "./routes";
import { accounts as seeded } from "../src/mocks/identities";

async function fillLogin(page: Page, email: string) {
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"));
  await expect(page.getByRole("navigation", { name: "Main" }).first()).toBeVisible();
}

async function signIn(page: Page, who: RoleName | "assistant") {
  await page.goto("/login");
  await fillLogin(page, who === "assistant" ? seeded.assistant : accounts[who]);
}

async function switchUser(page: Page, who: RoleName | "assistant") {
  await page.getByRole("button", { name: /^Account menu,/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await page.waitForURL((u) => u.pathname.startsWith("/login"));
  await fillLogin(page, who === "assistant" ? seeded.assistant : accounts[who]);
}

const navLink = (page: Page, name: string) =>
  page.getByRole("navigation", { name: "Main" }).first().getByRole("link", { name, exact: true });

const tab = (page: Page, name: string) => page.getByRole("tab", { name, exact: true });

async function openCourseByTitle(page: Page, title: string) {
  await navLink(page, "Courses").click();
  await page.waitForURL(/\/courses/);
  await page.getByRole("link", { name: new RegExp(title) }).first().click();
  await page.waitForURL(/\/course\?id=/);
  await expect(page.getByRole("heading", { name: new RegExp(title) }).first()).toBeVisible();
}

test("teacher configures periods, applies suggestions with overwrite:false, sets status, publishes, and assistant/student views respect permissions & visibility", async ({
  page,
}) => {
  await signIn(page, "teacher");
  await openCourseByTitle(page, "Algorithms and Data Structures");

  // Open Gradebook and switch to Final grades mode.
  await tab(page, "Gradebook").click();
  await page.waitForURL(/\/course\/grades/);
  const modes = page.getByRole("group", { name: "Gradebook mode" });
  await expect(modes.getByRole("button", { name: "Final grades" })).toBeVisible();
  await modes.getByRole("button", { name: "Final grades" }).click();

  const board = page.getByRole("table", { name: "Final grades" });
  await expect(board).toBeVisible();

  // Default university period "Final" exists and computes half-up suggestions + unpublished-draft warnings.
  const periodTabs = page.getByRole("tablist", { name: "Period" });
  await expect(periodTabs.getByRole("tab", { name: /Final/ })).toBeVisible();

  const mayaRow = board.locator("tbody tr").filter({ has: page.getByRole("rowheader", { name: /Maya Okafor/ }) });
  await expect(mayaRow).toContainText("Suggested: 32 (31.50)");
  await expect(mayaRow).not.toContainText("unpublished draft");

  const danielRow = board.locator("tbody tr").filter({ has: page.getByRole("rowheader", { name: /Daniel Kovalenko/ }) });
  await expect(danielRow).toContainText("Suggested: 15");
  await expect(danielRow).toContainText("1 unpublished draft");

  // Period settings: delete empty default "Final", then apply school_year preset and bind modules.
  await page.getByRole("button", { name: "Period settings" }).click();
  let dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await dialog.getByRole("button", { name: "Delete period: Final" }).click();
  await dialog.getByRole("region", { name: "Delete period" }).getByRole("button", { name: "Delete period" }).click();

  // Empty preset options appear inside the dialog (and on the board behind it).
  await dialog.getByRole("button", { name: /Semester 1, Semester 2 & Year/ }).click();
  await expect(dialog.getByRole("button", { name: "Edit period: Semester 1" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Edit period: Semester 2" })).toBeVisible();
  await expect(dialog.getByRole("button", { name: "Edit period: Year" })).toBeVisible();

  // Bind Foundations to Semester 1, Sorting to Semester 2.
  await dialog.getByRole("button", { name: "Edit period: Semester 1" }).click();
  await dialog.getByLabel("Foundations", { exact: true }).check();
  await dialog.getByRole("button", { name: "Save period" }).click();
  await expect(dialog.getByRole("button", { name: "Edit period: Semester 2" })).toBeVisible();

  await dialog.getByRole("button", { name: "Edit period: Semester 2" }).click();
  await dialog.getByLabel("Sorting", { exact: true }).check();
  await dialog.getByRole("button", { name: "Save period" }).click();
  await expect(dialog.getByRole("button", { name: "Edit period: Year" })).toBeVisible();

  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);

  // Verify 3 period columns (Semester 1, Semester 2, Year) and suggestions/warnings.
  await expect(periodTabs.getByRole("tab")).toHaveCount(3);
  await expect(mayaRow.locator("td").nth(0)).toContainText("Suggested: 32 (31.50)");
  await expect(danielRow.locator("td").nth(1)).toContainText("1 unpublished draft");
  await expect(danielRow.locator("td").nth(2)).toContainText("2 child periods missing");

  // Manual edit on Maya's Semester 1 cell, including client-side validation check first.
  await mayaRow.locator("td").nth(0).getByRole("button", { name: "Edit final grade" }).click();
  const mayaEditor = mayaRow.locator("td").nth(0).getByRole("form", { name: /Edit final grade: Maya Okafor/ });
  await mayaEditor.getByLabel("Score").fill("105");
  await mayaEditor.getByRole("button", { name: "Save draft" }).click();
  await expect(mayaEditor.getByRole("alert")).toContainText("Enter a number from 0 to 100");

  await mayaEditor.getByLabel("Score").fill("99");
  await mayaEditor.getByLabel("Comment").fill("Excellent algorithms work");
  await mayaEditor.getByRole("button", { name: "Save draft" }).click();
  await expect(mayaEditor).toHaveCount(0);
  await expect(mayaRow.locator("td").nth(0)).toContainText("Draft");
  await expect(mayaRow.locator("td").nth(0)).toContainText("99");
  await expect(mayaRow.locator("td").nth(0)).toContainText("Excellent algorithms work");

  // Apply suggested for Semester 1 with overwrite: false -> preserves Maya's 99, fills the other 6 active students.
  await periodTabs.getByRole("tab", { name: /Semester 1/ }).click();
  await page.getByRole("button", { name: "Apply suggested" }).click();
  dialog = page.getByRole("dialog");
  const overwriteCheckbox = dialog.getByLabel("Overwrite existing draft scores or statuses");
  await expect(overwriteCheckbox).not.toBeChecked();
  await dialog.getByRole("button", { name: "Apply" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Applied 6, skipped 1." })).toBeVisible();
  await expect(mayaRow.locator("td").nth(0)).toContainText("99");

  const sofiaRow = board.locator("tbody tr").filter({ has: page.getByRole("rowheader", { name: /Sofia Marchetti/ }) });
  await expect(sofiaRow.locator("td").nth(0)).toContainText("Draft");
  await expect(sofiaRow.locator("td").nth(0)).toContainText("20");

  // Enter special statuses in Semester 2: Daniel = Exempt, Ivan = Not attested; and leave an unpublished draft (85) for Maya.
  await danielRow.locator("td").nth(1).getByRole("button", { name: "Edit final grade" }).click();
  const danielEditor = danielRow.locator("td").nth(1).getByRole("form", { name: /Edit final grade: Daniel Kovalenko/ });
  await danielEditor.getByRole("group", { name: "Grade type" }).getByRole("button", { name: "Status" }).click();
  await danielEditor.getByLabel("Special status").selectOption("exempt");
  await danielEditor.getByRole("button", { name: "Save draft" }).click();
  await expect(danielRow.locator("td").nth(1)).toContainText("Exempt");

  const ivanRow = board.locator("tbody tr").filter({ has: page.getByRole("rowheader", { name: /Ivan Petrenko/ }) });
  await ivanRow.locator("td").nth(1).getByRole("button", { name: "Edit final grade" }).click();
  const ivanEditor = ivanRow.locator("td").nth(1).getByRole("form", { name: /Edit final grade: Ivan Petrenko/ });
  await ivanEditor.getByRole("group", { name: "Grade type" }).getByRole("button", { name: "Status" }).click();
  await ivanEditor.getByLabel("Special status").selectOption("not_attested");
  await ivanEditor.getByRole("button", { name: "Save draft" }).click();
  await expect(ivanRow.locator("td").nth(1)).toContainText("Not attested");

  // Publish Semester 1 drafts (7 active students).
  await periodTabs.getByRole("tab", { name: /Semester 1/ }).click();
  await page.getByRole("button", { name: "Publish drafts (7)" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Published 7 final grade(s)." })).toBeVisible();
  await expect(mayaRow.locator("td").nth(0)).toContainText("99");
  await expect(mayaRow.locator("td").nth(0)).toContainText("Published");

  // Publish Semester 2 drafts (Daniel + Ivan = 2), THEN save an unpublished draft for Maya in Semester 2.
  await periodTabs.getByRole("tab", { name: /Semester 2/ }).click();
  await page.getByRole("button", { name: "Publish drafts (2)" }).click();
  dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Publish" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(page.getByRole("status").filter({ hasText: "Published 2 final grade(s)." })).toBeVisible();

  // Daniel has Semester 1 = 15 (published) and Semester 2 = Exempt (skipped) -> Year rollup now suggests 15!
  await expect(danielRow.locator("td").nth(2)).toContainText("Suggested: 15");

  // Save unpublished draft 85 for Maya in Semester 2 (to prove students never see unpublished drafts).
  await mayaRow.locator("td").nth(1).getByRole("button", { name: "Edit final grade" }).click();
  const mayaSem2Editor = mayaRow.locator("td").nth(1).getByRole("form", { name: /Edit final grade: Maya Okafor/ });
  await mayaSem2Editor.getByLabel("Score").fill("85");
  await mayaSem2Editor.getByRole("button", { name: "Save draft" }).click();
  await expect(mayaRow.locator("td").nth(1)).toContainText("Draft");
  await expect(mayaRow.locator("td").nth(1)).toContainText("85");

  // Check history on Maya's Semester 1 cell (newest first: Published, Saved draft).
  await mayaRow.locator("td").nth(0).getByRole("button", { name: "History" }).click();
  dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("Final grade history — Maya Okafor");
  const historyItems = dialog.locator("ol li");
  await expect(historyItems).toHaveCount(2);
  await expect(historyItems.nth(0)).toContainText("Published");
  await expect(historyItems.nth(0)).toContainText("99");
  await expect(historyItems.nth(1)).toContainText("Saved draft");
  await expect(historyItems.nth(1)).toContainText("Excellent algorithms work");
  await dialog.getByRole("button", { name: "Close" }).click();
  await expect(dialog).toHaveCount(0);

  // ---- Review Focus #3: Assistant sees Final grades read-only ----
  await switchUser(page, "assistant");
  await openCourseByTitle(page, "Algorithms and Data Structures");
  await tab(page, "Gradebook").click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Final grades" }).click();

  await expect(board).toBeVisible();
  await expect(board).toContainText("99");
  await expect(page.getByRole("button", { name: "Period settings" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Apply suggested" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: /Publish/ })).toHaveCount(0);
  await expect(board.getByRole("button", { name: "Edit final grade" })).toHaveCount(0);
  await expect(board.getByRole("button", { name: "History" }).first()).toBeVisible();

  // ---- Review Focus #4: Student sees published final grades only (never unpublished drafts) ----
  await switchUser(page, "student");
  await openCourseByTitle(page, "Algorithms and Data Structures");
  await tab(page, "My grades").click();
  await page.waitForURL(/\/course\/grades/);

  const studentCard = page.locator("section[aria-labelledby='fg-student-title']");
  await expect(studentCard).toBeVisible();
  await expect(studentCard).toContainText("Semester 1");
  await expect(studentCard).toContainText("99 / 100");
  await expect(studentCard).toContainText("Excellent algorithms work");
  // Unpublished draft in Semester 2 (85) must never appear.
  await expect(studentCard).not.toContainText("Semester 2");
  await expect(studentCard).not.toContainText("85");

  // Course with 0 published final grades renders no Final grades card.
  await openCourseByTitle(page, "Databases");
  await tab(page, "My grades").click();
  await page.waitForURL(/\/course\/grades/);
  await expect(page.getByText("Your total")).toBeVisible();
  await expect(page.locator("section[aria-labelledby='fg-student-title']")).toHaveCount(0);

  // /grades overview shows published final grades on CS 201 only (in Autumn 2026 term).
  await navLink(page, "Grades").click();
  await page.waitForURL(/\/grades/);
  await page.getByLabel("Term").selectOption("Autumn 2026");
  const cs201Section = page.locator("section[aria-label='Algorithms and Data Structures']");
  await expect(cs201Section).toBeVisible();
  await expect(cs201Section).toContainText("Semester 1: 99 / 100");
  await expect(cs201Section).not.toContainText("Semester 2");
  await expect(cs201Section).not.toContainText("85");

  const dbSection = page.locator("section[aria-label='Databases']");
  await expect(dbSection).toBeVisible();
  await expect(dbSection.locator("[aria-label='Final grades']")).toHaveCount(0);
});

test("creating a new course in university mode initializes a default Final period", async ({ page }) => {
  await signIn(page, "teacher");
  await navLink(page, "Courses").click();
  await page.getByRole("link", { name: "New course" }).click();
  await page.waitForURL(/\/courses\/new/);
  await page.getByLabel("Course title").fill("Compilers");
  await page.getByRole("button", { name: "Create course" }).click();
  await page.waitForURL(/\/course\/settings/);

  await tab(page, "Gradebook").click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Final grades" }).click();
  await expect(page.getByRole("tablist", { name: "Period" }).getByRole("tab", { name: /Final/ })).toBeVisible();
});

test("the student's grades overview opens on the newest term, not the last one alphabetically", async ({ page }) => {
  await signIn(page, "student");
  await navLink(page, "Grades").click();
  await page.waitForURL(/\/grades/);
  // "Spring 2026" sorts after "Autumn 2026" as text, but it ended earlier.
  await expect(page.getByLabel("Term")).toHaveValue("Autumn 2026");
});
