import { expect, test, type Page } from "@playwright/test";
import { accounts, PASSWORD, type RoleName } from "./routes";

async function fillLogin(page: Page, email: string) {
  await page.getByLabel("Email").fill(email);
  await page.getByLabel("Password", { exact: true }).fill(PASSWORD);
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await page.waitForURL((u) => !u.pathname.startsWith("/login"));
  await expect(page.getByRole("navigation", { name: "Main" }).first()).toBeVisible();
}

async function signIn(page: Page, role: RoleName) {
  await page.goto("/login");
  await fillLogin(page, accounts[role]);
}

async function switchUser(page: Page, role: RoleName) {
  await page.getByRole("button", { name: /^Account menu,/ }).click();
  await page.getByRole("menuitem", { name: "Sign out" }).click();
  await page.waitForURL((u) => u.pathname.startsWith("/login"));
  await fillLogin(page, accounts[role]);
}

async function openCourseByTitle(page: Page, title: string) {
  await page.getByRole("navigation", { name: "Main" }).first().getByRole("link", { name: "Courses", exact: true }).click();
  await page.waitForURL(/\/courses/);
  await page.getByRole("link", { name: new RegExp(title) }).first().click();
  await page.waitForURL(/\/course\?id=/);
}

test("teacher creates, validates, publishes a link item and student opens and marks it done", async ({ page }) => {
  await signIn(page, "teacher");
  await openCourseByTitle(page, "Algorithms and Data Structures");

  // Create a draft link item from section controls.
  await page.getByRole("button", { name: "Link" }).first().click();
  await page.getByLabel("Title").fill("External Rust Book");
  await page.getByRole("button", { name: "Create and edit" }).click();
  await page.waitForURL(/\/course\/item\/edit/);

  // Publish is disabled while URL is missing, and invalid scheme shows validation error.
  const publishBtn = page.getByRole("button", { name: "Publish", exact: true });
  await expect(publishBtn).toBeDisabled();
  await page.getByLabel("Web address (URL)").fill("javascript:alert(1)");
  await expect(page.getByText(/Enter a valid http:\/\/ or https:\/\/ address/)).toBeVisible();
  await expect(publishBtn).toBeDisabled();

  // Fill valid URL, wait for autosave, and publish.
  await page.getByLabel("Web address (URL)").fill("https://doc.rust-lang.org/book/");
  await expect(page.getByText(/^Saved /)).toBeVisible();
  await expect(publishBtn).toBeEnabled();
  await publishBtn.click();
  await expect(page.getByText("Published")).toBeVisible();

  // Switch to student, open the link item, verify external anchor attributes and mark done.
  await switchUser(page, "student");
  await openCourseByTitle(page, "Algorithms and Data Structures");
  await page.getByRole("link", { name: /External Rust Book/ }).first().click();
  await page.waitForURL(/\/course\/item\?id=/);

  const openLink = page.getByRole("link", { name: "Open link" });
  await expect(openLink).toHaveAttribute("href", "https://doc.rust-lang.org/book/");
  await expect(openLink).toHaveAttribute("target", "_blank");
  await expect(openLink).toHaveAttribute("rel", /noopener/);

  await page.getByRole("button", { name: "Mark as done" }).click();
  await expect(page.getByRole("button", { name: "Done" })).toBeVisible();
});
