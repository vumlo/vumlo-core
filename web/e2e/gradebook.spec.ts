import { expect, test, type Page } from "@playwright/test";
import { accounts, PASSWORD, type RoleName } from "./routes";
import { courseHref } from "../src/lib/routes";

async function signIn(page: Page, role: RoleName) {
  await page.goto("/login");
  await page.getByLabel("Email").fill(accounts[role]);
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"));
  await expect(page.locator("header").first()).toBeVisible();
}

const firstCourse = (page: Page) => page.evaluate(async () => (await (await fetch("/api/v1/me/courses?limit=100")).json()).items[0].id as string);

test("the gradebook shows a total per student and opens the Structure mode", async ({ page }) => {
  await signIn(page, "teacher");
  await page.goto(courseHref(await firstCourse(page), "grades"));
  await expect(page.getByRole("columnheader", { name: /^Total/ })).toBeVisible();
  await expect(page.getByRole("link", { name: "Download Excel" })).toHaveAttribute("href", /\/gradebook\/export\.xlsx$/);
  const modes = page.getByRole("group", { name: "Gradebook mode" });
  await expect(modes.getByRole("button", { name: "Grade", exact: true })).toHaveAttribute("aria-pressed", "true");
  await modes.getByRole("button", { name: "Structure" }).click();
  await expect(page.getByRole("heading", { name: "Total", exact: true })).toBeVisible();
  await expect(page.getByLabel("Target points")).toHaveValue("100");
  await expect(page.getByLabel("Pass mark")).toHaveValue("60");
  await page.getByLabel("Pass mark").fill("50");
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.locator(".alert-danger")).toHaveCount(0);
  await expect(page.getByLabel("Pass mark")).toHaveValue("50");
});

test("a student sees a total of the course", async ({ page }) => {
  await signIn(page, "student");
  await page.goto(courseHref(await firstCourse(page), "grades"));
  await expect(page.getByText("Your total")).toBeVisible();
});

test("Counts in shows section hint in course layout and group picker in custom layout", async ({ page }) => {
  await signIn(page, "teacher");
  // Navigate to the first course via SPA links so in-memory MSW state persists.
  await page.getByRole("navigation", { name: "Main" }).first().getByRole("link", { name: "Courses", exact: true }).click();
  await page.waitForURL(/\/courses/);
  await page.getByRole("link", { name: /Algorithms and Data Structures/ }).first().click();
  await page.waitForURL(/\/course\?id=/);

  // Course layout: New assignment dialog shows the section hint.
  await page.getByRole("button", { name: "Assignment" }).first().click();
  await expect(page.getByText(/Follows course section/)).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();

  // Switch to custom layout and create two custom groups in Structure mode.
  await page.getByRole("tab", { name: "Gradebook", exact: true }).click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Structure" }).click();
  await page.getByRole("radio", { name: /My layout/ }).click();
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.getByRole("textbox", { name: "Group name" })).toBeVisible();
  await page.getByRole("textbox", { name: "Group name" }).fill("Labs");
  await page.getByRole("button", { name: "New group" }).click();
  await expect(page.getByRole("heading", { name: "Labs" })).toBeVisible();
  await page.getByRole("textbox", { name: "Group name" }).fill("Exams");
  await page.getByRole("button", { name: "New group" }).click();
  await expect(page.getByRole("heading", { name: "Exams" })).toBeVisible();

  // Create a new assignment and pick "Labs" in Counts in.
  await page.getByRole("tab", { name: "Content", exact: true }).click();
  await page.waitForURL(/\/course\?id=/);
  await page.getByRole("button", { name: "Assignment" }).first().click();
  await page.getByLabel("Title").fill("Lab 99");
  await page.getByLabel("Counts in").selectOption({ label: "Labs" });
  await page.getByRole("button", { name: "Create and edit" }).click();
  await page.waitForURL(/\/course\/item\/edit/);

  // Editing settings keeps "Labs" selected and lets the teacher move it to "Exams".
  const labsOption = await page.getByLabel("Counts in").locator("option", { hasText: "Labs" }).getAttribute("value");
  expect(labsOption).toBeTruthy();
  await expect(page.getByLabel("Counts in")).toHaveValue(labsOption!);

  await page.getByLabel("Counts in").selectOption({ label: "Exams" });
  await page.getByRole("button", { name: "Save settings" }).click();
  await expect(page.getByText("Saved.")).toBeVisible();

  // Navigate to Gradebook Structure via breadcrumb -> Gradebook tab to confirm placement persisted.
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("link").first().click();
  await page.waitForURL(/\/course\?id=/);
  await page.getByRole("tab", { name: "Gradebook", exact: true }).click();
  await page.waitForURL(/\/course\/grades/);
  await page.getByRole("group", { name: "Gradebook mode" }).getByRole("button", { name: "Structure" }).click();
  const examsSection = page.locator("section", { has: page.getByRole("heading", { name: "Exams" }) });
  await expect(examsSection.getByText("Lab 99")).toBeVisible();
});
